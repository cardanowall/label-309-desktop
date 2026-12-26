//! Inbox commands.
//!
//! What they read and write says only that a record is for an identity, never what
//! is in it, so none needs the vault unlocked. Finding such records does, and is the
//! work of the Inbox engine; `trigger_inbox_scan` only wakes it.

use serde::{Deserialize, Serialize};
use specta::Type;
use tauri::{AppHandle, State};
use tauri_specta::Event as _;

use crate::db::inbox::{BlockedSenderRow, InboxFilter, InboxMessage, InboxScope};
use crate::db::records::RecordKey;
use crate::db::sought::Sought;
use crate::ipc::commands::{shown, with_state};
use crate::ipc::error::{IpcError, IpcErrorCode};
use crate::ipc::events::InboxChanged;
use crate::ipc::paging::{page_of, OpenPageDto, RecordCursorDto};
use crate::network::DeploymentNetwork;
use crate::state::AppState;

/// What is to be opened: one slot of one item, by one identity.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Type)]
pub struct InboxKeyDto {
    /// The record.
    pub record: RecordKey,
    /// Matched item index.
    pub item_idx: u32,
    /// Slot index the identity matched.
    pub slot_idx: u32,
    /// Recipient identity id.
    pub identity_id: String,
}

/// The renderer-facing list scope, mapped onto the DAO [`InboxScope`]. Blocked
/// senders are not a list scope (they are hidden from both folders and managed
/// through [`list_blocked_senders`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum InboxScopeDto {
    /// The active mailbox: non-dismissed records from non-blocked senders.
    #[default]
    Inbox,
    /// The archive: dismissed records from non-blocked senders.
    Dismissed,
}

impl From<InboxScopeDto> for InboxScope {
    fn from(dto: InboxScopeDto) -> Self {
        match dto {
            InboxScopeDto::Inbox => Self::Inbox,
            InboxScopeDto::Dismissed => Self::Dismissed,
        }
    }
}

/// What a page of the Inbox is narrowed to.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Type)]
pub struct InboxFilterDto {
    /// Which folder to list.
    pub scope: InboxScopeDto,
    /// Only what was not read.
    pub unread_only: bool,
    /// The transaction of the message that is open. It stays among the unread ones after it
    /// was read, and the page says where it is.
    pub open: Option<String>,
    /// Only what this identity can open; every identity's without it.
    pub identity_id: Option<String>,
    /// Only what is found by this: a part of the name of a contact who signed it, or the
    /// beginning of its transaction hash or of a signer's key. Everything if it is empty.
    pub search: String,
}

impl InboxFilterDto {
    fn as_filter<'a>(&'a self, sought: Option<&'a Sought>) -> InboxFilter<'a> {
        InboxFilter {
            scope: self.scope.into(),
            unread_only: self.unread_only,
            open: self.open.as_deref(),
            identity_id: self.identity_id.as_deref(),
            sought,
        }
    }
}

/// Who signed a message, as far as the user knows them, worked out from the record's
/// signer at read time so it tracks the current identity set and address book.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum TrustBadge {
    /// The record was signed by one of the user's own identities.
    #[serde(rename = "self")]
    Zelf,
    /// The record was signed by a contact.
    Contact {
        /// What the user calls them.
        label: String,
        /// Whether the user has made sure that the key is theirs. Otherwise the name is no
        /// more than what the user calls whoever has the key.
        is_checked: bool,
    },
    /// The signer is unknown, or the record is unsigned.
    Unverified,
}

/// A slot of a message that one of the user's identities can open.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct InboxRecipientDto {
    /// The identity.
    pub identity_id: String,
    /// The item (file).
    pub item_idx: u32,
    /// The slot in the item's envelope (decimal string).
    pub slot_idx: String,
}

/// One message of the Inbox: one record, however many files it has and however many
/// of the user's identities it is for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct InboxItemDto {
    /// The order of arrival (decimal string). With `block_time` it is the row's
    /// place in the list.
    pub mirror_seq: String,
    /// The transaction hash.
    pub tx_hash: String,
    /// The SHA-256 of its bytes (hex).
    pub sha256: String,
    /// The chain it is on.
    pub network: DeploymentNetwork,
    /// How many files there are.
    pub item_count: u32,
    /// How many recipients the record is sealed to. The others stay unknown.
    pub slot_count: u32,
    /// Whether it is sealed with the post-quantum hybrid.
    pub is_pq: bool,
    /// What of it can be opened, and by which identity. Never empty.
    pub recipients: Vec<InboxRecipientDto>,
    /// Whether the user has read it.
    pub read: bool,
    /// Whether the user has dismissed it.
    pub dismissed: bool,
    /// The height of the block (decimal string).
    pub block_height: String,
    /// When the block was made (unix seconds, decimal string).
    pub block_time: String,
    /// How deep the block lies (decimal string).
    pub num_confirmations: String,
    /// The key that signed it (hex). Of several, the one `trust` is about.
    pub signer_ed25519: Option<String>,
    /// Who that is to the user.
    pub trust: TrustBadge,
}

/// The name of the post-quantum hybrid in the registry of key algorithms.
const PQ_KEM: &str = "mlkem768x25519";

impl From<InboxMessage> for InboxItemDto {
    fn from(message: InboxMessage) -> Self {
        let InboxMessage {
            record,
            recipients,
            sender,
            read,
            dismissed,
        } = message;
        let trust = match &sender {
            Some(sender) if sender.is_self => TrustBadge::Zelf,
            Some(sender) => match &sender.contact_label {
                Some(label) => TrustBadge::Contact {
                    label: label.clone(),
                    is_checked: sender.is_checked,
                },
                None => TrustBadge::Unverified,
            },
            None => TrustBadge::Unverified,
        };
        Self {
            mirror_seq: record.mirror_seq.to_string(),
            tx_hash: record.tx_hash,
            sha256: record.sha256,
            network: record.network,
            item_count: u32::try_from(record.item_count).unwrap_or(u32::MAX),
            slot_count: u32::try_from(record.slot_count).unwrap_or(u32::MAX),
            is_pq: record.kem.as_deref() == Some(PQ_KEM),
            recipients: recipients
                .into_iter()
                .map(|r| InboxRecipientDto {
                    identity_id: r.identity_id,
                    item_idx: u32::try_from(r.item_idx).unwrap_or(u32::MAX),
                    slot_idx: r.slot_idx.to_string(),
                })
                .collect(),
            read,
            dismissed,
            block_height: record.block_height.to_string(),
            block_time: record.block_time.to_string(),
            num_confirmations: record.num_confirmations.to_string(),
            signer_ed25519: sender.map(|sender| sender.ed25519_pub),
            trust,
        }
    }
}

/// A page of the messages, the newest block first. `after` is the place of the last
/// row the window has.
#[tauri::command]
pub async fn list_inbox(
    app: AppHandle,
    filter: InboxFilterDto,
    after: Option<RecordCursorDto>,
    limit: u32,
) -> Result<OpenPageDto<InboxItemDto, RecordCursorDto>, IpcError> {
    with_state(&app, move |_, state| {
        let after = after.map(|cursor| cursor.read()).transpose()?;
        state
            .db()
            .with_snapshot(|conn| {
                let shown = crate::provider::shown(conn)?;
                let sought = Sought::read(conn, &filter.search)?;
                let filter = filter.as_filter(sought.as_ref());
                let page = page_of(limit, |limit| {
                    crate::db::inbox::page(conn, shown, filter, after, limit)
                })?;
                let open_place = crate::db::inbox::open_place(conn, shown, filter)?;
                rusqlite::Result::Ok(page.with_open(open_place.map(RecordCursorDto::from)))
            })
            .map_err(|_| IpcError::internal())
    })
    .await
}

/// How far the search for messages in the records is. Safe while locked.
#[tauri::command]
pub fn inbox_status(
    state: State<'_, AppState>,
) -> Result<crate::inbox::InboxScanStatusDto, IpcError> {
    Ok(state.inbox_status())
}

/// Trigger an immediate inbox scan (manual refresh). A no-op (still `Ok`) when no
/// engine is running. Safe while locked.
#[tauri::command]
pub fn trigger_inbox_scan(state: State<'_, AppState>) -> Result<(), IpcError> {
    state.wake_inbox();
    Ok(())
}

/// Mark a message read or unread.
#[tauri::command]
pub async fn set_inbox_read(
    app: AppHandle,
    message: RecordKey,
    read: bool,
) -> Result<(), IpcError> {
    with_state(&app, move |app, state| {
        let done = state.db().with_tx(|tx| {
            crate::db::inbox::mark_read(tx, crate::provider::shown(tx)?, &message, read)
        });
        marked(app, done)
    })
    .await
}

/// Dismiss a message or bring it back.
#[tauri::command]
pub async fn set_inbox_dismissed(
    app: AppHandle,
    message: RecordKey,
    dismissed: bool,
) -> Result<(), IpcError> {
    with_state(&app, move |app, state| {
        let done = state.db().with_tx(|tx| {
            crate::db::inbox::mark_dismissed(tx, crate::provider::shown(tx)?, &message, dismissed)
        });
        marked(app, done)
    })
    .await
}

/// The answer to a request to mark a message. The window may show a message that is no
/// longer here, for instance right after the user has chosen another gateway.
fn marked(app: &AppHandle, done: anyhow::Result<Option<bool>>) -> Result<(), IpcError> {
    match done {
        Ok(Some(changed)) => {
            if changed {
                announce_change(app);
            }
            Ok(())
        }
        Ok(None) => Err(IpcError::new(
            IpcErrorCode::RecordNotStored,
            "The message is not among the records.",
        )),
        Err(_) => Err(IpcError::internal()),
    }
}

/// Tell the window that what it has read of the Inbox is out of date.
pub(crate) fn announce_change(app: &AppHandle) {
    let _ = InboxChanged {}.emit(app);
}

/// Block or unblock a SENDER by their Ed25519 signing key. Blocking hides every
/// record that signer authored — past and future — from both the Inbox and
/// Dismissed scopes; unblocking restores them. An unsigned record names no sender,
/// so it can never be blocked (the renderer disables Block for it).
#[tauri::command]
pub async fn set_sender_blocked(
    app: AppHandle,
    ed25519_pub: String,
    blocked: bool,
) -> Result<(), IpcError> {
    with_state(&app, move |app, state| {
        let conn = state.db().get().map_err(|_| IpcError::internal())?;
        let changed = crate::db::inbox::block_sender(&conn, &ed25519_pub, blocked)
            .map_err(|_| IpcError::internal())?;
        if changed {
            announce_change(app);
        }
        Ok(())
    })
    .await
}

/// List every blocked sender for the management view, newest block first.
///
/// Read-only public read-model (a signing key + a block time + a hidden-record
/// count; no secret material), safe while locked.
#[tauri::command]
pub async fn list_blocked_senders(app: AppHandle) -> Result<Vec<BlockedSenderDto>, IpcError> {
    with_state(&app, move |_, state| {
        let conn = state.db().get().map_err(|_| IpcError::internal())?;
        let rows = crate::db::inbox::list_blocked_senders(&conn, shown(&conn)?)
            .map_err(|_| IpcError::internal())?;
        Ok(rows.into_iter().map(BlockedSenderDto::from_row).collect())
    })
    .await
}

/// How many messages of every identity are neither read nor dismissed, for the badge
/// in the sidebar.
#[tauri::command]
pub async fn inbox_unread_count(app: AppHandle) -> Result<u32, IpcError> {
    with_state(&app, move |_, state| state.unread_count()).await
}

/// One blocked sender for the renderer's management view — no secret material.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct BlockedSenderDto {
    /// The blocked sender's Ed25519 signing key (lowercase hex).
    pub ed25519_pub: String,
    /// When the block was set, unix seconds as a decimal string.
    pub blocked_at: String,
    /// The address-book label for this signer, when it is a known contact.
    pub contact_label: Option<String>,
    /// The number of distinct inbox records this signer authored — the count now
    /// hidden by the block.
    pub hidden_count: u32,
}

impl BlockedSenderDto {
    fn from_row(row: BlockedSenderRow) -> Self {
        Self {
            ed25519_pub: row.ed25519_pub,
            blocked_at: row.blocked_at.to_string(),
            contact_label: row.contact_label,
            hidden_count: u32::try_from(row.hidden_count.max(0)).unwrap_or(u32::MAX),
        }
    }
}
