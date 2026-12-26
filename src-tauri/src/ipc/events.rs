//! Typed events the core emits to the webview.
//!
//! Events are the push half of the IPC surface: the renderer subscribes through
//! the generated bindings and the core emits typed payloads. Like command
//! returns, an event payload is a **public DTO** — it never carries secret
//! material. Events are registered with the `tauri-specta` builder via
//! `collect_events!` and mounted with `Builder::mount_events`, so their
//! TypeScript types are generated from these definitions and cannot drift.

use serde::{Deserialize, Serialize};
use specta::Type;
use tauri_specta::Event;

use crate::files::ChosenFileDto;
use crate::inbox::InboxScanStatusDto;
use crate::ipc::commands::publish::PublishedDto;
use crate::notify::Subject;
use crate::provider::dto::ProbeReport;
use crate::publish::progress::{Progress, Stage};
use crate::state::LockStatus;
use crate::sync::SyncStatusDto;
use crate::updates::UpdateStatus;

/// Emitted whenever the lock state changes (the explicit Lock command, or an
/// unlock — manual, or the startup keychain auto-unlock).
///
/// Carries the public [`LockStatus`] projection so the renderer can update its
/// lock indicator and gate sensitive UI without polling. Non-secret by
/// construction.
#[derive(Debug, Clone, Serialize, Deserialize, Type, Event)]
pub struct LockStateChanged(pub LockStatus);

/// Emitted whenever a provider's balance changes (the initial snapshot plus every
/// live `balance_changed` frame from the gateway's balance SSE stream).
///
/// Carries the account, so that a late frame of a gateway that has another key by now is
/// not taken for the balance of that one. The balance is the raw gateway value — USD
/// micro-cents as a decimal string, NEVER a float and NEVER arrears-adjusted.
#[derive(Debug, Clone, Serialize, Deserialize, Type, Event)]
pub struct ProviderBalanceChanged {
    /// The account it is of, as `ProviderDto::account` has it.
    pub account: String,
    /// Raw gateway balance, USD micro-cents, decimal string.
    pub balance_usd_micros: String,
}

/// Emitted after a provider's conformance probe runs and its result is persisted,
/// so the UI's badge updates without re-reading the provider list.
#[derive(Debug, Clone, Serialize, Deserialize, Type, Event)]
pub struct ProviderProbeChanged {
    /// The provider that was probed.
    pub provider_id: String,
    /// The probe report just persisted.
    pub report: ProbeReport,
}

/// Emitted when a gateway cannot be used because the system's keychain does not let the app
/// have its key, and when it does again.
#[derive(Debug, Clone, Serialize, Deserialize, Type, Event)]
pub struct KeysWithheldChanged(pub bool);

/// Emitted whenever the reading of the active gateway's feed gets on, or another
/// gateway is active. Every frame is about the gateway that is active by then: one that
/// was left says nothing more.
#[derive(Debug, Clone, Serialize, Deserialize, Type, Event)]
pub struct SyncStatusChanged(pub SyncStatusDto);

/// Emitted when a list of records (Explorer, Inbox, Sent) that was read before is out of
/// date: records came or moved, or the chain has grown above them.
#[derive(Debug, Clone, Serialize, Deserialize, Type, Event)]
pub struct RecordsChanged {
    /// Whether the lists show the feed of another gateway now, so that nothing of what
    /// they had is in them.
    pub another_feed: bool,
}

/// Emitted whenever the search for messages in the records gets on.
#[derive(Debug, Clone, Serialize, Deserialize, Type, Event)]
pub struct InboxScanChanged(pub InboxScanStatusDto);

/// Emitted when a list of messages, their count or the list of blocked senders that was
/// read before is out of date, for another reason than the records themselves:
/// messages were found or marked, a sender was blocked, a contact has another name.
#[derive(Debug, Clone, Serialize, Deserialize, Type, Event)]
pub struct InboxChanged {}

/// Emitted when a publication that is not finished got on, stopped, was given up or is
/// done, so that the list of them is out of date.
#[derive(Debug, Clone, Serialize, Deserialize, Type, Event)]
pub struct PublicationsChanged {}

/// Emitted when something of an archive of the user's data may have come in: identities,
/// contacts, drafts or gateways. The other events tell of the rest of it.
#[derive(Debug, Clone, Serialize, Deserialize, Type, Event)]
pub struct ArchiveTaken {}

/// Emitted when the app, asking the gateway by itself, has found out how a publication
/// ended that is over now. How one ends that the user began, continues or gives up is the
/// answer to that command.
#[derive(Debug, Clone, Serialize, Deserialize, Type, Event)]
pub struct PublicationAnswered {
    /// The publication.
    pub id: String,
    /// The records that were published by the answer, which are in Sent. None means that
    /// nothing was published, and nothing paid.
    pub records: Vec<PublishedDto>,
}

/// Emitted while a publication is running: at every new step, and a few times a second
/// while a file is read, sealed or stored.
#[derive(Debug, Clone, Serialize, Deserialize, Type, Event)]
pub struct PublishProgressChanged {
    /// The publication.
    pub id: String,
    pub stage: Stage,
    /// The record it is at, from 0, of how many.
    pub record: u32,
    pub records: u32,
    /// The file of that record it is at, from 0, of how many. A stored list of Merkle
    /// leaves is one of them.
    pub file: u32,
    pub files: u32,
    /// How much of the file is done, in bytes. Decimal: a large number is not exact in
    /// JavaScript.
    pub done_bytes: String,
    pub total_bytes: String,
    /// The gateway does not answer. It goes on when the gateway does.
    pub waiting: bool,
}

impl PublishProgressChanged {
    /// How far the publication `id` is.
    #[must_use]
    pub fn new(id: &str, progress: Progress) -> Self {
        Self {
            id: id.to_string(),
            stage: progress.stage,
            record: progress.part,
            records: progress.parts,
            file: progress.file,
            files: progress.files,
            done_bytes: progress.done_bytes.to_string(),
            total_bytes: progress.total_bytes.to_string(),
            waiting: progress.waiting,
        }
    }
}

/// Emitted when the user dropped files on the window.
#[derive(Debug, Clone, Serialize, Deserialize, Type, Event)]
pub struct FilesDropped {
    pub files: Vec<ChosenFileDto>,
    /// Where they fell, in physical pixels from the upper left corner of the page.
    pub x: i32,
    pub y: i32,
}

/// Emitted when the user chose files or dropped them, and some of them cannot be taken.
#[derive(Debug, Clone, Serialize, Deserialize, Type, Event)]
pub struct FilesNotTaken {
    /// What can be written of the name of one.
    pub name: String,
    pub count: u32,
}

/// What a download is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum DownloadPhaseDto {
    /// Other downloads go first.
    Waiting,
    /// The content is being downloaded.
    Downloading,
    /// The content is being decrypted and compared with the record.
    Checking,
}

/// Emitted while an item is being opened or a record is checked online: at every new
/// phase and, as long as one runs, a few times a second. Public DTO; no secret
/// material.
#[derive(Debug, Clone, Serialize, Deserialize, Type, Event)]
pub struct DownloadProgressChanged {
    /// The id the window started the download with.
    pub id: String,
    /// What it is doing.
    pub phase: DownloadPhaseDto,
    /// How many bytes of the phase are done (decimal string).
    pub done_bytes: String,
    /// How many there are, when that is known (decimal string).
    pub total_bytes: Option<String>,
}

/// Emitted when the user chose an item of the menu, or its shortcut, that is up to the
/// window.
#[derive(Debug, Clone, Serialize, Deserialize, Type, Event)]
pub struct MenuNavigate {
    /// A screen by its name, or something to do: `search.focus`, `palette`,
    /// `theme.toggle`, `updates`, `file.save`, `file.close`.
    pub target: String,
}

/// Emitted when the user clicked a notification of the app: what it was about is to be
/// shown.
#[derive(Debug, Clone, Serialize, Deserialize, Type, Event)]
pub struct NotificationOpened(pub Subject);

/// A record in Sent has another status than before.
#[derive(Debug, Clone, Serialize, Deserialize, Type, Event)]
pub struct SentLifecycleChanged {
    /// The publish id whose lifecycle changed.
    pub poe_id: String,
    /// The new lifecycle status (`submitting | confirming | confirmed | failed`).
    pub status: String,
    /// The Cardano transaction hash, when known.
    pub tx_hash: Option<String>,
    /// Whether this is the first that is said of its failure.
    pub has_just_failed: bool,
}

/// Emitted whenever more is known of new versions of the app, or the user chose something
/// about them. Percents of a download come one by one.
#[derive(Debug, Clone, Serialize, Deserialize, Type, Event)]
pub struct UpdateStatusChanged(pub UpdateStatus);
