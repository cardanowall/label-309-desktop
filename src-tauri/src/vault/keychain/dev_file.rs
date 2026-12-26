//! What a debug build has in the place of the system's keychain: a file beside the vault.
//!
//! To the keychain of macOS every build is another app, so it would ask at every launch of
//! `cargo tauri dev`. A file asks nobody.
//!
//! It protects nothing, for whatever runs as the user can read it. No release has any of
//! this.

use std::io;
use std::path::{Path, PathBuf};

use zeroize::Zeroizing;

use super::one_item::Place;
use crate::vault::errors::VaultError;

/// The name of the file in the data folder.
const FILE: &str = "dev-keychain.json";

/// The file.
pub struct DevFile(PathBuf);

impl DevFile {
    /// The one in the data folder `folder`.
    #[must_use]
    pub fn new(folder: &Path) -> Self {
        Self(folder.join(FILE))
    }
}

fn unavailable(err: &io::Error) -> VaultError {
    eprintln!("the file in the place of the keychain: {err}");
    VaultError::KeychainUnavailable
}

impl Place for DevFile {
    fn read(&mut self) -> Result<Option<Zeroizing<Vec<u8>>>, VaultError> {
        match std::fs::read(&self.0) {
            Ok(bytes) => Ok(Some(Zeroizing::new(bytes))),
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(err) => Err(unavailable(&err)),
        }
    }

    fn write(&mut self, bytes: &[u8]) -> Result<(), VaultError> {
        let written = crate::durable_file::replace(&self.0, bytes);
        written.map(drop).map_err(|err| unavailable(&err))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_written_is_read_by_the_next_one() {
        let folder = tempfile::TempDir::new().unwrap();
        assert_eq!(DevFile::new(folder.path()).read(), Ok(None));
        for bytes in [b"first".as_slice(), b"second"] {
            DevFile::new(folder.path()).write(bytes).unwrap();
            let read = DevFile::new(folder.path()).read().unwrap();
            assert_eq!(read.as_deref().map(Vec::as_slice), Some(bytes));
        }
    }

    #[test]
    fn a_file_that_cannot_be_read_is_not_taken_for_none() {
        let folder = tempfile::TempDir::new().unwrap();
        std::fs::create_dir(folder.path().join(FILE)).unwrap();
        let read = DevFile::new(folder.path()).read();
        assert_eq!(read, Err(VaultError::KeychainUnavailable));
    }

    #[cfg(unix)]
    #[test]
    fn nobody_else_can_read_the_file() {
        use std::os::unix::fs::PermissionsExt as _;
        let folder = tempfile::TempDir::new().unwrap();
        DevFile::new(folder.path()).write(b"secret").unwrap();
        let file = std::fs::metadata(folder.path().join(FILE)).unwrap();
        assert_eq!(file.permissions().mode() & 0o777, 0o600);
    }
}
