//! The vault's internal error type and its mapping to the public [`IpcError`].
//!
//! [`VaultError`] is rich enough for the core to branch on internally, but its
//! detail never reaches the webview: each variant becomes an [`IpcError`] with a stable
//! [`IpcErrorCode`] and a static, non-secret message.

use crate::ipc::error::{IpcError, IpcErrorCode};

/// An internal vault failure.
///
/// Deliberately not `Serialize`/`Type`: it carries no secret material, but it is
/// an *internal* type, and the only thing that crosses the boundary is the
/// mapped [`IpcError`]. Keeping the SDK's richer error detail (which can name
/// parameters or lengths) on this side of the wall is the point.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VaultError {
    /// This passphrase does not open the vault.
    WrongPassphrase,
    /// The operation needs the passphrase of the vault and did not get it, or the vault
    /// opens by a passphrase only.
    PassphraseRequired,
    /// A vault must not be protected with this passphrase, or with none: too short, or
    /// not the same on every keyboard.
    PassphraseUnusable,
    /// The vault file is not as this app wrote it: cut short, changed, or damaged.
    VaultCorrupt,
    /// The vault file has a format this version of the app does not know, so a
    /// later version wrote it. Nothing here can judge its content.
    NewerFormat,
    /// The system's keychain cannot be read or written now, or the system has none.
    KeychainUnavailable,
    /// The keychain is there, and the key of this vault is not in it.
    DeviceKeyMissing,
    /// A create was requested but a vault already exists.
    VaultExists,
    /// An operation needs a vault but none exists yet.
    NoVault,
    /// The vault has no identity with this id.
    UnknownIdentity,
    /// The text is not a Label 309 identity seed.
    SeedParse,
    /// This device has seen a later revision of the vault than the file has.
    RollbackDetected,
    /// Whether this device has seen a later revision cannot be told: the keychain, which
    /// this vault opens with too, cannot be read now.
    RevisionUnknown,
    /// The vault file on disk is not the one the session that is about to rewrite
    /// it was opened from, so the session's bundle may lack what the file holds.
    /// Writing would erase it; the caller locks and unlocks to pick the file up.
    ChangedOnDisk,
    /// Too many identities for one vault.
    Full,
    /// Too long a label.
    LabelTooLong,
    /// A label that could be written and never be read again.
    LabelUnusable,
    /// A cryptographic primitive failed where it cannot, or the system gave no random
    /// bytes.
    Crypto,
    /// The vault file could not be read or written. The detail, which can name a path,
    /// never crosses the boundary.
    Io,
}

impl From<VaultError> for IpcError {
    fn from(err: VaultError) -> Self {
        use VaultError as E;
        let (code, message) = match err {
            E::WrongPassphrase => (
                IpcErrorCode::WrongPassphrase,
                "The passphrase is incorrect.",
            ),
            E::PassphraseRequired => (
                IpcErrorCode::PassphraseRequired,
                "This needs the passphrase of the vault.",
            ),
            E::PassphraseUnusable => (
                IpcErrorCode::PassphraseUnusable,
                "Choose a longer passphrase of ordinary characters.",
            ),
            E::VaultCorrupt => (IpcErrorCode::VaultCorrupt, "The vault file is damaged."),
            E::NewerFormat => (
                IpcErrorCode::VaultNewerFormat,
                "The vault was written by a newer version of the app.",
            ),
            E::KeychainUnavailable => (
                IpcErrorCode::KeychainUnavailable,
                "The system keychain is unavailable on this device.",
            ),
            E::DeviceKeyMissing => (
                IpcErrorCode::DeviceKeyMissing,
                "The key of this vault is not in the system keychain.",
            ),
            E::VaultExists => (IpcErrorCode::VaultExists, "A vault already exists."),
            E::NoVault => (IpcErrorCode::NoVault, "No vault exists yet."),
            E::UnknownIdentity => (IpcErrorCode::NoVault, "No such identity is loaded."),
            E::SeedParse => (IpcErrorCode::SeedParse, "The seed could not be parsed."),
            E::RollbackDetected => (
                IpcErrorCode::RollbackDetected,
                "The vault file is older than the one last used on this device.",
            ),
            E::RevisionUnknown => (
                IpcErrorCode::RevisionUnknown,
                "The system keychain cannot tell whether this is the latest vault of this device.",
            ),
            E::ChangedOnDisk => (
                IpcErrorCode::VaultChangedOnDisk,
                "The vault file changed outside this session. Lock and unlock to load it.",
            ),
            E::Full => (
                IpcErrorCode::VaultFull,
                "There is no room for another identity in the vault.",
            ),
            E::LabelTooLong => (IpcErrorCode::InvalidParams, "The label is too long."),
            E::LabelUnusable => (
                IpcErrorCode::InvalidParams,
                "A label cannot begin with that character.",
            ),
            E::Crypto | E::Io => return Self::internal(),
        };
        Self::new(code, message)
    }
}

impl std::fmt::Display for VaultError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}

impl std::error::Error for VaultError {}
