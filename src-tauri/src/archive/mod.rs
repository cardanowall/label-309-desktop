//! An archive: what the user has in the app, in one encrypted file, to be taken to another
//! device or kept as a copy. The user knows it as a backup.
//!
//! What the app knows and holds for no secret is always in it: contacts, drafts, what was
//! published and what is under way, what was done with messages, and the gateways. The
//! identities and the API keys of the gateways are in it only if the user said so, each on
//! its own. The settings are not: they are about a device.
//!
//! A passphrase of its own opens it, for there is no other device whose keychain could. So
//! the file is the same whatever is in it, and says to nobody what that is.
//!
//! - [`format`] is the frame and the encryption;
//! - [`secrets`] is what comes first in it, and is only ever in memory that is wiped;
//! - the rest is a database ([`ArchivedData`]), which knows by itself how to be taken over;
//! - [`check`] says whether what was read can be shown and used.

mod check;
mod format;
mod secrets;

use std::fs::File;
use std::io::{Read as _, Seek as _};

use crate::db::archive::ArchivedData;
use crate::db::OpenError;
use crate::ipc::error::{IpcError, IpcErrorCode};
use crate::saves::{Destination, SaveError, Saves};
use crate::secret::SecretInput;
use crate::vault::errors::VaultError;

pub use secrets::{GatewayKey, Secrets};

/// The ending of the name of an archive.
pub const ENDING: &str = "cwbackup";

/// What is in an archive.
#[derive(Debug)]
pub struct Contents {
    /// When it was made (unix seconds).
    pub created_at: i64,
    pub secrets: Secrets,
    pub data: ArchivedData,
}

/// Why there is no archive, or none that is of use.
#[derive(Debug)]
pub enum ArchiveError {
    /// The passphrase is not the one it was made with.
    WrongPassphrase,
    /// It must not be made with this passphrase.
    PassphraseUnusable,
    /// The file is no archive, or not as it was written.
    Damaged,
    /// A later version of the app wrote it.
    Newer,
    /// The file cannot be read.
    Unreadable,
    /// It was not written.
    NotSaved(SaveError),
    /// What it was to hold could not be read or put together.
    Internal,
}

impl From<ArchiveError> for IpcError {
    fn from(error: ArchiveError) -> Self {
        let (code, message) = match error {
            ArchiveError::WrongPassphrase => return VaultError::WrongPassphrase.into(),
            ArchiveError::PassphraseUnusable => return VaultError::PassphraseUnusable.into(),
            ArchiveError::NotSaved(error) => return error.into(),
            ArchiveError::Internal => return Self::internal(),
            ArchiveError::Damaged => (
                IpcErrorCode::ArchiveDamaged,
                "The file is no archive of this app, or it is damaged.",
            ),
            ArchiveError::Newer => (
                IpcErrorCode::ArchiveNewerFormat,
                "A newer version of the app wrote this archive.",
            ),
            ArchiveError::Unreadable => (
                IpcErrorCode::FileUnavailable,
                "The archive could not be read.",
            ),
        };
        Self::new(code, message)
    }
}

/// Write an archive to `place`. It takes that name only after it was read back whole:
/// whoever relies on it may have nothing else.
///
/// `allowed` is asked while it is being written, as in [`Saves::write`].
///
/// # Errors
///
/// [`ArchiveError::PassphraseUnusable`], [`ArchiveError::NotSaved`], and
/// [`ArchiveError::Internal`] if what is in it cannot be put together.
pub fn save(
    saves: &Saves,
    place: &Destination,
    allowed: &dyn Fn() -> bool,
    contents: Contents,
    passphrase: &SecretInput,
) -> Result<(), ArchiveError> {
    let key = format::NewKey::of(passphrase)?;
    let Contents {
        created_at,
        secrets,
        mut data,
    } = contents;
    let first = secrets
        .encode(created_at)
        .map_err(|_| ArchiveError::Internal)?;
    let database = data.bytes().map_err(|_| ArchiveError::Internal)?;
    saves
        .write(place, allowed, |file| {
            let plaintext = first.as_slice().chain(&*database);
            format::write(file, &key, plaintext, allowed)?;
            file.rewind()?;
            let is_whole = format::read(file, |header| key.opening(header))
                .and_then(read_contents)
                .is_ok();
            if is_whole {
                Ok(())
            } else {
                Err(std::io::Error::other("the archive is not as it was written").into())
            }
        })
        .map_err(ArchiveError::NotSaved)
}

/// Open the archive in `file`.
///
/// # Errors
///
/// Returns why it cannot be.
pub fn open(file: &mut File, passphrase: &SecretInput) -> Result<Contents, ArchiveError> {
    format::read(file, |header| header.open(passphrase)).and_then(read_contents)
}

fn read_contents(mut plaintext: format::Plaintext<'_>) -> Result<Contents, ArchiveError> {
    let read = (|| {
        let (created_at, secrets) = Secrets::read(&mut plaintext)?;
        let len = plaintext.left().ok_or(ArchiveError::Damaged)?;
        let data = ArchivedData::read(&mut plaintext, len).map_err(|error| match error {
            OpenError::Newer { .. } => ArchiveError::Newer,
            _ => ArchiveError::Damaged,
        })?;
        let contents = Contents {
            created_at,
            secrets,
            data,
        };
        if check::is_sound(&contents) {
            Ok(contents)
        } else {
            Err(ArchiveError::Damaged)
        }
    })();
    // The file may be whole, on a disk that is not.
    read.map_err(|error| {
        if plaintext.is_unreadable() {
            ArchiveError::Unreadable
        } else {
            error
        }
    })
}

#[cfg(test)]
mod tests;
