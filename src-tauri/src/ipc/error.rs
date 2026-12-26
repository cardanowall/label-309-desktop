//! The single error type every IPC command returns.
//!
//! The renderer branches on a **stable machine `code`**, never on human text —
//! the same discipline the gateway's RFC 7807 problem bodies follow, so the UI's
//! error handling stays valid when wording or translations change. The `code`
//! is a typed enum (a TypeScript union in the generated bindings), so an
//! exhaustive `switch` in the renderer is compile-checked against the set of
//! codes the core can actually raise.
//!
//! An [`IpcError`] carries only a `code` and a **non-secret** human `message`.
//! It must never carry seed, key, passphrase, or plaintext material: it is a
//! public DTO marshaled to the webview like any command result, so the
//! no-secret-in-IPC rule applies to it in full. Internal failures collapse to
//! [`IpcErrorCode::Internal`] with a generic message rather than leaking the
//! underlying error's detail.

use serde::de::value::{Error as CodeError, StrDeserializer};
use serde::de::IntoDeserializer;
use serde::{Deserialize, Serialize};
use specta::Type;

/// The stable, machine-readable classification of an IPC failure.
///
/// Lowercase-kebab on the wire (matching the gateway's code style) and a typed
/// union in the bindings, so the renderer can switch on it exhaustively. Codes
/// are append-only: a code's meaning never changes once shipped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "kebab-case")]
pub enum IpcErrorCode {
    /// The app is locked and the requested command needs an unlocked session.
    /// The renderer should route the user through unlock and retry.
    Locked,
    /// A sensitive operation requires explicit native confirmation that has not
    /// been obtained (the confirmation prompt has not yet run or was not
    /// satisfied). Distinct from [`Self::ConfirmationDenied`].
    ConfirmationRequired,
    /// The user actively declined the native confirmation for a sensitive
    /// operation. The operation was not performed; this is not an error to retry
    /// automatically.
    ConfirmationDenied,
    /// The command was rejected by a rate limit and may be retried after a
    /// backoff. (The limiter itself lands with the commands it guards.)
    RateLimited,
    /// The gateway rejected the API key (HTTP 401) on an authenticated call — the
    /// key is invalid or for the wrong plane. Distinct from a generic internal
    /// failure: the renderer surfaces a "set a new key" state, and a 401 on a
    /// balance/probe is the authoritative "key invalid" signal (since `has_key` only
    /// means a local key locator exists, not that it is valid). A `403` is NOT mapped
    /// here — an edge/proxy policy can return it without the key being bad — so it
    /// collapses to a generic internal failure instead.
    KeyRejected,
    /// The command is part of the catalogue but its behaviour is not implemented
    /// in this build yet. Used so the surface can be declared ahead of its
    /// implementation without a renderer ever calling an undefined command.
    NotImplemented,
    /// The passphrase does not open the vault, or is not the one the first files of a
    /// publication were sealed with. The renderer surfaces an inline field error and lets
    /// the user retry.
    WrongPassphrase,
    /// The operation needs a passphrase, the one of the vault or the one files are being
    /// sealed with, and it was not given.
    PassphraseRequired,
    /// A vault must not be protected with this passphrase: it is too short, or has
    /// characters that are not the same on every keyboard.
    PassphraseUnusable,
    /// The vault file is damaged. The renderer offers to set it aside and to begin a
    /// new vault from the seed backups.
    VaultCorrupt,
    /// A newer version of the app wrote the vault file. The renderer asks the user to
    /// update the app.
    VaultNewerFormat,
    /// The system's keychain cannot be used now, or the system has none. The renderer
    /// offers to try again, and the passphrase if the vault has one.
    KeychainUnavailable,
    /// The keychain works, and the key of this vault is not in it: the vault came from
    /// another device, or the item was removed. Trying again does not help. The renderer
    /// offers the passphrase, or to begin a new vault from the seed backups.
    DeviceKeyMissing,
    /// A vault already exists; a create cannot clobber it.
    VaultExists,
    /// No vault exists yet; the renderer routes the user to the create flow.
    NoVault,
    /// Seed-import text could not be parsed as a Label 309 identity seed
    /// (mixed-case bech32, a bad checksum, the wrong length, or unknown form).
    SeedParse,
    /// The vault file is older than the one last used on this device, so it may lack
    /// identities. The renderer asks whether to open it all the same.
    RollbackDetected,
    /// Whether the vault file is the one last used on this device cannot be told, for the
    /// system's keychain cannot be read now. The renderer asks whether to open it all the
    /// same.
    RevisionUnknown,
    /// The vault has as many identities as it takes.
    VaultFull,
    /// The file the user chose is no archive of this app, or it is damaged.
    ArchiveDamaged,
    /// A newer version of the app wrote the archive. The renderer asks the user to update
    /// the app.
    ArchiveNewerFormat,
    /// The vault file on disk is newer than the unlocked session, so a change
    /// from this session would erase what the newer file holds. Nothing was
    /// written; the renderer asks the user to lock and unlock.
    VaultChangedOnDisk,
    /// The app's data is not open, so the command has nothing to work on. The
    /// renderer shows the recovery screen in this state and calls only the
    /// commands that work without the data.
    NotReady,
    /// No active provider is configured (or the named provider does not exist).
    /// The renderer routes the user to add or select a provider.
    NoActiveProvider,
    /// The configured gateway could not be reached (connect / DNS / TLS failure
    /// during a probe). The renderer surfaces a retryable "gateway offline" state.
    ProviderUnreachable,
    /// The gateway has no FX snapshot yet (a `503` / `fx-stale` at quote time): a
    /// quote could not be priced. Retryable — the renderer surfaces "pricing
    /// temporarily unavailable" and re-requests, never a fabricated price.
    QuoteUnavailable,
    /// The gateway rejected the quote inputs, or the quote does not belong to what is
    /// being published. (A quote that ran out during a publish is replaced by the core.)
    QuoteRejected,
    /// The content/ciphertext upload to storage failed. The renderer surfaces a
    /// retryable upload error; nothing was published.
    UploadFailed,
    /// The storage network does not accept the file, now or later. Nothing was
    /// published, and trying again does not help.
    StorageRejected,
    /// The gateway cannot store files for this account, whatever its balance: the
    /// operator has given it no storage, or has none left. The renderer sends the user
    /// to the operator.
    StorageUnavailable,
    /// The record is larger than a transaction can carry: it has too many files, too many
    /// recipients, or both.
    RecordTooLarge,
    /// The gateway rejected the `/publish` itself (a malformed record, a validation
    /// failure, or another publish-time refusal that is not a funding shortfall).
    PublishRejected,
    /// The sealed copy of a file is gone after it was sent and before the gateway said that
    /// it has it. To continue means to store the file anew, and to pay for that.
    SealedCopyLost,
    /// The record was sent, and no usable answer came back: it may be published
    /// already. The app sends the same bytes again by itself until the gateway
    /// answers, which charges nothing twice. Sent shows the publication meanwhile.
    PublishUnconfirmed,
    /// The publication would cost more now than the user agreed to. It waits in Sent for
    /// the user to agree to the new price.
    PriceChanged,
    /// A publication of the same content, for the same readers, is not finished yet. The
    /// renderer sends the user to it.
    AlreadyUnderWay,
    /// The copy of a record that was sent and not answered is damaged on this device, so
    /// the app cannot find out what became of it.
    RecordDamaged,
    /// The gateway publishes to another chain than it did when the publication was
    /// confirmed.
    NetworkChanged,
    /// The gateway is another one, or has another key, than when the price was asked for or
    /// the record was sent.
    AccountChanged,
    /// The gateway cannot be changed or removed while a publication on it is not finished.
    GatewayInUse,
    /// The app is being replaced by a newer version and restarts in a moment, so nothing is
    /// published or saved any more.
    BeingReplaced,
    /// What was given as the address of a gateway is not one: not an `http` or `https` URL,
    /// or one with more in it than an address, such as a query or a password.
    GatewayAddressInvalid,
    /// The API key would go to a gateway on the public internet unencrypted.
    GatewayNotEncrypted,
    /// The account balance is below the publish cost. The desktop has no top-up
    /// affordance of its own; the renderer surfaces that the user must add funds
    /// with their gateway operator. The publish did not happen.
    InsufficientFunds,
    /// The account owes its gateway money (a reversed payment drove its balance
    /// below zero), so the gateway refuses every publish until a top-up clears
    /// the debt. Unlike `InsufficientFunds`, no cheaper record or fresh quote
    /// gets through. The renderer tells the user to settle the balance with
    /// their gateway operator. The publish did not happen.
    AccountInArrears,
    /// A file the composer referenced by path is gone at publish time. The renderer
    /// prompts the user to re-attach it.
    FileUnavailable,
    /// A file is not the one it was when the publish read it for the first time.
    /// Nothing of it was sent. The renderer prompts the user to add it again.
    FileChanged,
    /// A sealed publish was given recipients of mixed KEM (different key lengths) in
    /// one record. Each scheme needs a record of its own.
    MixedKem,
    /// A composer parameter failed validation: a malformed mirror URI, an
    /// impossible sealing-mode combination, or a missing/unexpected passphrase
    /// argument. The `message` names the offending field so the renderer can
    /// surface it inline at that field; nothing was quoted or published.
    InvalidParams,
    /// A Sent chain-verify was requested before the publish has a transaction hash
    /// (it has not yet been submitted/confirmed enough to carry one). Retryable —
    /// the renderer waits for the lifecycle to advance and retries; NO row state is
    /// changed.
    NotConfirmedYet,
    /// A Sent chain-verify cannot run because the row has no locally-stored
    /// canonical record bytes (`record_cbor` is NULL — e.g. a row from before the
    /// publish pipeline persisted them). This is distinct from a byte mismatch: the
    /// check is impossible, not failed, so NO verdict is recorded.
    NoLocalBytes,
    /// A Sent chain-verify could not reach a public explorer (every provider was
    /// unreachable, or served bytes that failed the integrity binding). Retryable —
    /// the on-chain truth is simply unavailable right now; NO row state is changed
    /// (the row is never marked verified or mismatched on a fetch failure).
    VerifyUnavailable,
    /// A Sent chain-verify found no transaction on chain under the row's hash (a
    /// public explorer definitively answered "no such transaction"). Retryable —
    /// the tx may not have propagated yet; NO row state is changed.
    TxNotFound,
    /// An offline check was asked about a record this device has no copy of. The
    /// renderer offers to check it online.
    RecordNotStored,
    /// The user cancelled the operation while it ran. The renderer says nothing: the
    /// user knows.
    Cancelled,
    /// The content of a record could not be fetched from any address it is stored
    /// at. The renderer offers to try again later.
    ContentUnavailable,
    /// What is stored at the addresses the record names is not the content the
    /// record describes. It is not shown.
    ContentMismatch,
    /// The content is larger than this build opens.
    ContentTooLarge,
    /// The record breaks the standard, or its encryption header does not hold
    /// together, so nothing in it can be opened, now or later.
    RecordInvalid,
    /// The disk could not take the content of a record while it was being opened or
    /// sealed, most likely because it is full.
    DiskFailed,
    /// A file could not be written where the user wanted it: the disk is full, the
    /// folder is gone or may not be written to. Nothing was left there.
    SaveFailed,
    /// An unexpected internal failure. The `message` is deliberately generic; the
    /// underlying cause is logged in the core, never marshaled to the webview.
    Internal,
    /// An inclusion certificate cannot be built because the batch's Merkle leaves
    /// are not in the local store (a record published before leaves were
    /// persisted locally, or stored leaves that no longer match the on-chain
    /// commitment). The proof needs the FULL leaf list; the renderer points the
    /// user at rebuilding the certificate from the published leaves-list instead.
    LeavesUnavailable,
}

impl IpcErrorCode {
    /// The code of a string from [`as_str`](Self::as_str).
    #[must_use]
    pub fn parse(code: &str) -> Option<Self> {
        let code: StrDeserializer<'_, CodeError> = code.into_deserializer();
        Self::deserialize(code).ok()
    }

    /// The stable kebab-case string form of the code.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Locked => "locked",
            Self::ConfirmationRequired => "confirmation-required",
            Self::ConfirmationDenied => "confirmation-denied",
            Self::RateLimited => "rate-limited",
            Self::KeyRejected => "key-rejected",
            Self::NotImplemented => "not-implemented",
            Self::WrongPassphrase => "wrong-passphrase",
            Self::PassphraseRequired => "passphrase-required",
            Self::PassphraseUnusable => "passphrase-unusable",
            Self::VaultCorrupt => "vault-corrupt",
            Self::VaultNewerFormat => "vault-newer-format",
            Self::KeychainUnavailable => "keychain-unavailable",
            Self::DeviceKeyMissing => "device-key-missing",
            Self::VaultExists => "vault-exists",
            Self::NoVault => "no-vault",
            Self::SeedParse => "seed-parse",
            Self::RollbackDetected => "rollback-detected",
            Self::RevisionUnknown => "revision-unknown",
            Self::VaultFull => "vault-full",
            Self::ArchiveDamaged => "archive-damaged",
            Self::ArchiveNewerFormat => "archive-newer-format",
            Self::VaultChangedOnDisk => "vault-changed-on-disk",
            Self::NotReady => "not-ready",
            Self::NoActiveProvider => "no-active-provider",
            Self::ProviderUnreachable => "provider-unreachable",
            Self::QuoteUnavailable => "quote-unavailable",
            Self::QuoteRejected => "quote-rejected",
            Self::UploadFailed => "upload-failed",
            Self::StorageRejected => "storage-rejected",
            Self::StorageUnavailable => "storage-unavailable",
            Self::RecordTooLarge => "record-too-large",
            Self::PublishRejected => "publish-rejected",
            Self::SealedCopyLost => "sealed-copy-lost",
            Self::PublishUnconfirmed => "publish-unconfirmed",
            Self::PriceChanged => "price-changed",
            Self::AlreadyUnderWay => "already-under-way",
            Self::RecordDamaged => "record-damaged",
            Self::NetworkChanged => "network-changed",
            Self::AccountChanged => "account-changed",
            Self::GatewayInUse => "gateway-in-use",
            Self::BeingReplaced => "being-replaced",
            Self::GatewayAddressInvalid => "gateway-address-invalid",
            Self::GatewayNotEncrypted => "gateway-not-encrypted",
            Self::InsufficientFunds => "insufficient-funds",
            Self::AccountInArrears => "account-in-arrears",
            Self::FileUnavailable => "file-unavailable",
            Self::FileChanged => "file-changed",
            Self::MixedKem => "mixed-kem",
            Self::InvalidParams => "invalid-params",
            Self::NotConfirmedYet => "not-confirmed-yet",
            Self::NoLocalBytes => "no-local-bytes",
            Self::VerifyUnavailable => "verify-unavailable",
            Self::TxNotFound => "tx-not-found",
            Self::RecordNotStored => "record-not-stored",
            Self::Cancelled => "cancelled",
            Self::ContentUnavailable => "content-unavailable",
            Self::ContentMismatch => "content-mismatch",
            Self::ContentTooLarge => "content-too-large",
            Self::RecordInvalid => "record-invalid",
            Self::DiskFailed => "disk-failed",
            Self::SaveFailed => "save-failed",
            Self::Internal => "internal",
            Self::LeavesUnavailable => "leaves-unavailable",
        }
    }
}

/// The error every command returns: a stable `code` plus a non-secret message.
#[derive(Debug, Clone, Serialize, Type)]
pub struct IpcError {
    /// The stable machine code the renderer branches on.
    pub code: IpcErrorCode,
    /// A short, non-secret, human-readable description. Never carries secret or
    /// plaintext material.
    pub message: String,
}

impl From<crate::saves::SaveError> for IpcError {
    fn from(err: crate::saves::SaveError) -> Self {
        use crate::saves::SaveError;
        match err {
            SaveError::Revoked => Self::locked(),
            SaveError::Closed => crate::state::being_replaced(),
            SaveError::Io(_) => {
                Self::new(IpcErrorCode::SaveFailed, "The file could not be written.")
            }
        }
    }
}

impl IpcError {
    /// Construct an error with an explicit code and a non-secret message.
    #[must_use]
    pub fn new(code: IpcErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    /// The session is locked; the command needs an unlocked session.
    #[must_use]
    pub fn locked() -> Self {
        Self::new(
            IpcErrorCode::Locked,
            "The vault is locked. Unlock to continue.",
        )
    }

    /// The app's data is not open yet.
    #[must_use]
    pub fn not_ready() -> Self {
        Self::new(IpcErrorCode::NotReady, "The app's data is not open.")
    }

    /// A sensitive operation needs native confirmation that was not obtained.
    ///
    /// The message is static: the renderer branches on the code and renders its
    /// own localized copy, and a static message guarantees no caller-supplied
    /// context (which could carry plaintext) ever rides out on an IPC error.
    #[must_use]
    pub fn confirmation_required() -> Self {
        Self::new(
            IpcErrorCode::ConfirmationRequired,
            "This action requires confirmation.",
        )
    }

    /// The user declined the native confirmation (or it could not complete).
    ///
    /// Static message — see [`Self::confirmation_required`].
    #[must_use]
    pub fn confirmation_denied() -> Self {
        Self::new(
            IpcErrorCode::ConfirmationDenied,
            "Confirmation was declined.",
        )
    }

    /// The command is declared but not yet implemented in this build.
    ///
    /// Static message — see [`Self::confirmation_required`].
    #[must_use]
    pub fn not_implemented() -> Self {
        Self::new(
            IpcErrorCode::NotImplemented,
            "This command is not implemented yet.",
        )
    }

    /// An internal failure with a generic, non-secret message.
    ///
    /// Use this for every unexpected error so the underlying detail (which may
    /// reference paths, addresses, or other sensitive context) never reaches the
    /// webview. Log the real cause in the core separately.
    #[must_use]
    pub fn internal() -> Self {
        Self::new(
            IpcErrorCode::Internal,
            "An unexpected internal error occurred.",
        )
    }
}

impl std::fmt::Display for IpcError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "[{}] {}", self.code.as_str(), self.message)
    }
}

impl std::error::Error for IpcError {}

#[cfg(test)]
mod tests {
    use super::*;

    /// The kebab-case wire form of each code is stable; the renderer's `switch`
    /// depends on these exact strings.
    #[test]
    fn codes_serialize_to_stable_kebab_strings() {
        let cases = [
            (IpcErrorCode::Locked, "locked"),
            (IpcErrorCode::ConfirmationRequired, "confirmation-required"),
            (IpcErrorCode::ConfirmationDenied, "confirmation-denied"),
            (IpcErrorCode::RateLimited, "rate-limited"),
            (IpcErrorCode::KeyRejected, "key-rejected"),
            (IpcErrorCode::NotImplemented, "not-implemented"),
            (IpcErrorCode::WrongPassphrase, "wrong-passphrase"),
            (IpcErrorCode::PassphraseRequired, "passphrase-required"),
            (IpcErrorCode::VaultCorrupt, "vault-corrupt"),
            (IpcErrorCode::KeychainUnavailable, "keychain-unavailable"),
            (IpcErrorCode::VaultExists, "vault-exists"),
            (IpcErrorCode::NoVault, "no-vault"),
            (IpcErrorCode::SeedParse, "seed-parse"),
            (IpcErrorCode::RollbackDetected, "rollback-detected"),
            (IpcErrorCode::RevisionUnknown, "revision-unknown"),
            (IpcErrorCode::VaultFull, "vault-full"),
            (IpcErrorCode::VaultChangedOnDisk, "vault-changed-on-disk"),
            (IpcErrorCode::NotReady, "not-ready"),
            (IpcErrorCode::NoActiveProvider, "no-active-provider"),
            (IpcErrorCode::ProviderUnreachable, "provider-unreachable"),
            (IpcErrorCode::QuoteUnavailable, "quote-unavailable"),
            (IpcErrorCode::QuoteRejected, "quote-rejected"),
            (IpcErrorCode::UploadFailed, "upload-failed"),
            (IpcErrorCode::StorageRejected, "storage-rejected"),
            (IpcErrorCode::StorageUnavailable, "storage-unavailable"),
            (IpcErrorCode::PublishRejected, "publish-rejected"),
            (IpcErrorCode::SealedCopyLost, "sealed-copy-lost"),
            (IpcErrorCode::PublishUnconfirmed, "publish-unconfirmed"),
            (IpcErrorCode::PriceChanged, "price-changed"),
            (IpcErrorCode::AlreadyUnderWay, "already-under-way"),
            (IpcErrorCode::RecordDamaged, "record-damaged"),
            (IpcErrorCode::NetworkChanged, "network-changed"),
            (IpcErrorCode::AccountChanged, "account-changed"),
            (IpcErrorCode::GatewayInUse, "gateway-in-use"),
            (IpcErrorCode::BeingReplaced, "being-replaced"),
            (
                IpcErrorCode::GatewayAddressInvalid,
                "gateway-address-invalid",
            ),
            (IpcErrorCode::GatewayNotEncrypted, "gateway-not-encrypted"),
            (IpcErrorCode::InsufficientFunds, "insufficient-funds"),
            (IpcErrorCode::AccountInArrears, "account-in-arrears"),
            (IpcErrorCode::FileUnavailable, "file-unavailable"),
            (IpcErrorCode::FileChanged, "file-changed"),
            (IpcErrorCode::MixedKem, "mixed-kem"),
            (IpcErrorCode::NotConfirmedYet, "not-confirmed-yet"),
            (IpcErrorCode::NoLocalBytes, "no-local-bytes"),
            (IpcErrorCode::VerifyUnavailable, "verify-unavailable"),
            (IpcErrorCode::TxNotFound, "tx-not-found"),
            (IpcErrorCode::RecordNotStored, "record-not-stored"),
            (IpcErrorCode::Cancelled, "cancelled"),
            (IpcErrorCode::ContentUnavailable, "content-unavailable"),
            (IpcErrorCode::ContentMismatch, "content-mismatch"),
            (IpcErrorCode::ContentTooLarge, "content-too-large"),
            (IpcErrorCode::RecordInvalid, "record-invalid"),
            (IpcErrorCode::DiskFailed, "disk-failed"),
            (IpcErrorCode::SaveFailed, "save-failed"),
            (IpcErrorCode::Internal, "internal"),
            (IpcErrorCode::LeavesUnavailable, "leaves-unavailable"),
        ];
        for (code, expected) in cases {
            assert_eq!(code.as_str(), expected);
            assert_eq!(IpcErrorCode::parse(expected), Some(code));
            let json = serde_json::to_string(&code).expect("serialize code");
            assert_eq!(json, format!("\"{expected}\""));
        }
        assert_eq!(IpcErrorCode::parse("a code of another version"), None);
    }

    /// `internal()` must not echo any underlying detail — it is the catch-all
    /// that prevents core error text from reaching the webview.
    #[test]
    fn internal_error_message_is_generic() {
        let err = IpcError::internal();
        assert_eq!(err.code, IpcErrorCode::Internal);
        assert_eq!(err.message, "An unexpected internal error occurred.");
    }

    /// Each constructor must produce its matching code — the renderer's `switch`
    /// keys off the code, so a constructor returning the wrong one would silently
    /// route a failure to the wrong branch.
    #[test]
    fn constructors_carry_their_matching_codes() {
        assert_eq!(IpcError::locked().code, IpcErrorCode::Locked);
        assert_eq!(
            IpcError::confirmation_required().code,
            IpcErrorCode::ConfirmationRequired
        );
        assert_eq!(
            IpcError::confirmation_denied().code,
            IpcErrorCode::ConfirmationDenied
        );
        assert_eq!(
            IpcError::not_implemented().code,
            IpcErrorCode::NotImplemented
        );
        assert_eq!(IpcError::internal().code, IpcErrorCode::Internal);
    }

    /// The full error serializes to the `{ code, message }` shape the renderer
    /// deserializes, with the code in its kebab form.
    #[test]
    fn error_serializes_to_code_plus_message() {
        let json = serde_json::to_value(IpcError::confirmation_denied()).expect("serialize error");
        assert_eq!(json["code"], "confirmation-denied");
        assert!(json["message"].is_string());
    }

    /// Error messages are static: none interpolates caller-supplied text, so an
    /// IPC error can never carry plaintext/secret context a caller passed in.
    #[test]
    fn messages_are_static_and_non_interpolated() {
        // The set of distinct error messages is fixed and small; each is a fixed
        // sentence with no placeholder remnants.
        for err in [
            IpcError::locked(),
            IpcError::confirmation_required(),
            IpcError::confirmation_denied(),
            IpcError::not_implemented(),
            IpcError::internal(),
        ] {
            assert!(!err.message.contains('{'), "message must not interpolate");
            assert!(!err.message.is_empty());
        }
    }
}
