//! The vault file: its frame, and reading and writing it as a whole.
//!
//! ```text
//! MAGIC(8) ‖ VERSION(2)
//!   ‖ length(4) ‖ PROTECTION     who can open the vault (see `protection`)
//!   ‖ length(4) ‖ CONTENTS       what is public of what is in it (see `contents`)
//!   ‖ SEAL(32)                   an HMAC, by the data key, of everything before it
//!   ‖ length(8) ‖ BODY           the seeds, encrypted by the data key (see `bundle`)
//! ```
//!
//! The two readable parts are apart because they change at different times. The
//! protection changes only when the user changes it, and wrapping the data key
//! needs the passphrase or the keychain. The contents change with every identity,
//! and that takes only the data key, which every open vault has.
//!
//! Lengths are read before any cryptography and checked against the file. Nothing
//! about security follows from this module: it only gets to the bytes that the data
//! key then vouches for.

use std::fs::File;
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};

use super::errors::VaultError;
use crate::durable_file;

/// The 8 bytes every vault file begins with.
pub const MAGIC: &[u8; 8] = b"L309VLT\0";
/// The version of the format.
pub const FORMAT_VERSION: u16 = 3;
/// The vault file in the data folder.
pub const VAULT_FILE: &str = "identities.vault";
/// The length of the seal.
pub const SEAL_LEN: usize = 32;
/// More than a vault file ever has: a full vault is well below it. What is longer is not
/// one, and is not read into memory.
const MAX_LEN: u64 = 4 * 1024 * 1024;

/// The parts of a vault file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VaultFile {
    /// The encoded [`Protection`](super::protection::Protection).
    pub protection: Vec<u8>,
    /// The encoded [`Contents`](super::contents::Contents).
    pub contents: Vec<u8>,
    /// The HMAC of [`sealed_part`](Self::sealed_part). Every write draws a new salt
    /// into the contents, so no two files have the same one.
    pub seal: [u8; SEAL_LEN],
    /// The encrypted bundle.
    pub body: Vec<u8>,
}

impl VaultFile {
    /// Everything before the seal, which is what it covers. The body is not in it:
    /// its key is derived from the salt in the contents, so a body of another write
    /// does not open.
    #[must_use]
    pub fn sealed_part(protection: &[u8], contents: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(MAGIC.len() + 10 + protection.len() + contents.len());
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&FORMAT_VERSION.to_be_bytes());
        for part in [protection, contents] {
            let len = u32::try_from(part.len()).expect("the readable parts are small");
            out.extend_from_slice(&len.to_be_bytes());
            out.extend_from_slice(part);
        }
        out
    }

    /// The bytes of the file.
    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Self::sealed_part(&self.protection, &self.contents);
        out.extend_from_slice(&self.seal);
        out.extend_from_slice(&(self.body.len() as u64).to_be_bytes());
        out.extend_from_slice(&self.body);
        out
    }

    /// Take a file apart.
    ///
    /// # Errors
    ///
    /// [`VaultError::NewerFormat`] for a file of a later version of the app, and
    /// [`VaultError::VaultCorrupt`] for anything else that is not a whole vault file.
    pub fn decode(bytes: &[u8]) -> Result<Self, VaultError> {
        let mut rest = bytes;
        if take(&mut rest, MAGIC.len())? != MAGIC {
            return Err(VaultError::VaultCorrupt);
        }
        match u16::from_be_bytes(take_array(&mut rest)?) {
            FORMAT_VERSION => {}
            newer if newer > FORMAT_VERSION => return Err(VaultError::NewerFormat),
            _ => return Err(VaultError::VaultCorrupt),
        }
        let mut part = || {
            let len = u32::from_be_bytes(take_array(&mut rest)?);
            take(&mut rest, len as usize).map(<[u8]>::to_vec)
        };
        let protection = part()?;
        let contents = part()?;
        let seal = take_array(&mut rest)?;
        let body_len = u64::from_be_bytes(take_array(&mut rest)?);
        // The body is the rest of the file, all of it.
        if usize::try_from(body_len) != Ok(rest.len()) {
            return Err(VaultError::VaultCorrupt);
        }
        Ok(Self {
            protection,
            contents,
            seal,
            body: rest.to_vec(),
        })
    }

    /// Read the vault file in `folder`.
    ///
    /// # Errors
    ///
    /// [`VaultError::NoVault`] if there is none, [`VaultError::Io`] if it cannot be
    /// read, and the errors of [`decode`](Self::decode).
    pub fn read(folder: &Path) -> Result<Self, VaultError> {
        let failed = |err: std::io::Error| match err.kind() {
            ErrorKind::NotFound => VaultError::NoVault,
            _ => VaultError::Io,
        };
        let path = vault_path(folder);
        // Asked before it is opened: opening something else than a file may never end.
        if !path.metadata().map_err(failed)?.is_file() {
            return Err(VaultError::Io);
        }
        let mut bytes = Vec::new();
        File::open(&path)
            .and_then(|file| file.take(MAX_LEN + 1).read_to_end(&mut bytes))
            .map_err(failed)?;
        if bytes.len() as u64 > MAX_LEN {
            return Err(VaultError::VaultCorrupt);
        }
        Self::decode(&bytes)
    }

    /// Put this file in the place of the one in `folder`, as a whole. Says whether it is
    /// sure to be there after a power cut.
    ///
    /// # Errors
    ///
    /// [`VaultError::Io`], with the file there as it was.
    pub fn replace(&self, folder: &Path) -> Result<bool, VaultError> {
        durable_file::replace(&vault_path(folder), &self.encode()).map_err(|_| VaultError::Io)
    }

    /// Put this file into `folder`, which has none. Says the same as
    /// [`replace`](Self::replace).
    ///
    /// # Errors
    ///
    /// [`VaultError::VaultExists`] if there is one after all, and [`VaultError::Io`].
    pub fn create(&self, folder: &Path) -> Result<bool, VaultError> {
        durable_file::create(&vault_path(folder), &self.encode()).map_err(|err| match err.kind() {
            ErrorKind::AlreadyExists => VaultError::VaultExists,
            _ => VaultError::Io,
        })
    }
}

/// Where the vault file of a data folder is.
#[must_use]
pub fn vault_path(folder: &Path) -> PathBuf {
    folder.join(VAULT_FILE)
}

fn take<'a>(rest: &mut &'a [u8], len: usize) -> Result<&'a [u8], VaultError> {
    let (taken, left) = rest.split_at_checked(len).ok_or(VaultError::VaultCorrupt)?;
    *rest = left;
    Ok(taken)
}

fn take_array<const N: usize>(rest: &mut &[u8]) -> Result<[u8; N], VaultError> {
    Ok(take(rest, N)?
        .try_into()
        .expect("as long as it was asked for"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn file() -> VaultFile {
        VaultFile {
            protection: vec![0xAB; 50],
            contents: vec![0xCD; 70],
            seal: [0xEF; SEAL_LEN],
            body: vec![0x12; 200],
        }
    }

    #[test]
    fn a_file_is_read_back_as_it_was_written() {
        let dir = TempDir::new().unwrap();
        assert_eq!(VaultFile::read(dir.path()), Err(VaultError::NoVault));
        file().create(dir.path()).unwrap();
        assert_eq!(VaultFile::read(dir.path()), Ok(file()));
    }

    #[test]
    fn what_cannot_be_a_vault_is_not_read_into_memory() {
        let dir = TempDir::new().unwrap();
        let path = vault_path(dir.path());
        let bytes = file().encode();
        std::fs::write(&path, &bytes).unwrap();
        // A file of this length takes no room on the disk, and all of it in memory.
        let longer = File::options().write(true).open(&path).unwrap();
        longer.set_len(1 << 40).unwrap();
        assert_eq!(VaultFile::read(dir.path()), Err(VaultError::VaultCorrupt));

        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        assert_eq!(VaultFile::read(dir.path()), Err(VaultError::Io));
    }

    #[test]
    fn a_file_cut_short_or_grown_anywhere_is_refused() {
        let whole = file().encode();
        for len in 0..whole.len() {
            assert_eq!(
                VaultFile::decode(&whole[..len]),
                Err(VaultError::VaultCorrupt),
                "cut to {len} bytes"
            );
        }
        let grown = [whole.as_slice(), &[0]].concat();
        assert_eq!(VaultFile::decode(&grown), Err(VaultError::VaultCorrupt));
    }

    #[test]
    fn a_length_that_lies_is_refused() {
        let whole = file().encode();
        for at in [10, 10 + 4 + 50, whole.len() - 200 - 8] {
            let mut lying = whole.clone();
            lying[at] = 0xFF;
            assert_eq!(VaultFile::decode(&lying), Err(VaultError::VaultCorrupt));
        }
    }

    #[test]
    fn a_later_format_is_told_from_a_damaged_file() {
        let mut later = file().encode();
        later[MAGIC.len() + 1] += 1;
        assert_eq!(VaultFile::decode(&later), Err(VaultError::NewerFormat));
        let mut other = file().encode();
        other[0] ^= 1;
        assert_eq!(VaultFile::decode(&other), Err(VaultError::VaultCorrupt));
    }
}
