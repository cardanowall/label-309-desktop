//! The frame of an archive and its encryption.
//!
//! ```text
//! MAGIC(8) ‖ VERSION(2)
//!   ‖ salt(16) ‖ m(4) ‖ t(4) ‖ p(4)   what makes a key of the passphrase, by Argon2id
//!   ‖ COMMITMENT(32)                  of that key to everything before it
//!   ‖ BODY                            the contents in sealed chunks, to the end of the file
//! ```
//!
//! The commitment tells a wrong passphrase from a damaged file before anything is
//! decrypted. The key of the body follows from the key and the commitment, so with every
//! salt it is another one, and nothing in the frame can be changed without the body no
//! longer opening. The chunks are numbered and the last one is marked, so one that is
//! missing, moved, or added is found as well.

use std::fs::File;
use std::io::{self, Read, Write};

use cardanowall::sealed_poe::{StreamOpener, StreamSealer, CHUNK_SIZE, SEALED_CHUNK_SIZE};
use zeroize::Zeroizing;

use super::ArchiveError;
use crate::saves::SaveError;
use crate::secret::SecretInput;
use crate::vault::crypto::{
    body_key, check_new_passphrase, commitment, passphrase_kek, random, same, KdfCost, Key,
    SALT_LEN,
};
use crate::vault::errors::VaultError;

/// The 8 bytes every archive begins with.
const MAGIC: &[u8; 8] = b"L309ARC\0";
/// The version of the frame. What is in it has versions of its own.
const VERSION: u16 = 1;
/// The bytes before the commitment.
const FRAME_LEN: usize = MAGIC.len() + 2 + SALT_LEN + 12;
const COMMITMENT_LEN: usize = 32;
/// The bytes a sealed chunk has beyond its content.
const TAG_LEN: usize = SEALED_CHUNK_SIZE - CHUNK_SIZE;

/// What stands before the body.
#[derive(PartialEq, Eq)]
pub(super) struct Header {
    frame: [u8; FRAME_LEN],
    commitment: [u8; COMMITMENT_LEN],
}

impl Header {
    fn parts(&self) -> Result<([u8; SALT_LEN], KdfCost), ArchiveError> {
        let after_version = MAGIC.len() + 2;
        let salt = self.frame[after_version..]
            .first_chunk()
            .expect("the frame has a salt");
        let number = |index: usize| {
            let at = after_version + SALT_LEN + 4 * index;
            let bytes = self.frame[at..].first_chunk().expect("and three numbers");
            u32::from_be_bytes(*bytes)
        };
        let cost = KdfCost::new(number(0), number(1), number(2));
        Ok((*salt, cost.map_err(|_| ArchiveError::Damaged)?))
    }

    /// The key of the body, if `passphrase` is the one. Takes as long as to open a vault.
    pub(super) fn open(&self, passphrase: &SecretInput) -> Result<Key, ArchiveError> {
        let (salt, cost) = self.parts()?;
        let kek = passphrase_kek(passphrase, &salt, cost).map_err(|error| match error {
            VaultError::WrongPassphrase => ArchiveError::WrongPassphrase,
            _ => ArchiveError::Internal,
        })?;
        if same(&commitment(&kek, &self.frame), &self.commitment) {
            Ok(body_key(&kek, &self.commitment))
        } else {
            Err(ArchiveError::WrongPassphrase)
        }
    }
}

/// The key of an archive that is to be written.
pub(super) struct NewKey {
    header: Header,
    body: Key,
}

impl NewKey {
    pub(super) fn of(passphrase: &SecretInput) -> Result<Self, ArchiveError> {
        check_new_passphrase(passphrase).map_err(|_| ArchiveError::PassphraseUnusable)?;
        let internal = |_| ArchiveError::Internal;
        let salt: [u8; SALT_LEN] = *random().map_err(internal)?;
        let kek = passphrase_kek(passphrase, &salt, KdfCost::NEW).map_err(internal)?;
        let (m, t, p) = KdfCost::NEW.parts();
        let mut frame = Vec::with_capacity(FRAME_LEN);
        frame.extend_from_slice(MAGIC);
        frame.extend_from_slice(&VERSION.to_be_bytes());
        frame.extend_from_slice(&salt);
        for number in [m, t, p] {
            frame.extend_from_slice(&number.to_be_bytes());
        }
        let frame: [u8; FRAME_LEN] = frame.try_into().expect("the frame has a fixed length");
        let commitment = commitment(&kek, &frame);
        Ok(Self {
            body: body_key(&kek, &commitment),
            header: Header { frame, commitment },
        })
    }

    /// The key as [`Header::open`] gives it, without the passphrase and the time that takes,
    /// if `header` is the one that was made with it: with any other, the passphrase would
    /// open nothing.
    pub(super) fn opening(&self, header: &Header) -> Result<Key, ArchiveError> {
        if *header == self.header {
            Ok(self.body.clone())
        } else {
            Err(ArchiveError::Damaged)
        }
    }
}

/// Write the header and everything `plaintext` has, sealed. `allowed` is asked before
/// every chunk.
pub(super) fn write(
    out: &mut impl Write,
    key: &NewKey,
    mut plaintext: impl Read,
    allowed: &dyn Fn() -> bool,
) -> Result<(), SaveError> {
    out.write_all(&key.header.frame)?;
    out.write_all(&key.header.commitment)?;
    let mut sealer = StreamSealer::new(&*key.body);
    // One chunk ahead, for the last one says that it is.
    let mut chunk = next_chunk(&mut plaintext)?;
    loop {
        if !allowed() {
            return Err(SaveError::Revoked);
        }
        let next = if chunk.len() == CHUNK_SIZE {
            next_chunk(&mut plaintext)?
        } else {
            Zeroizing::default()
        };
        let is_last = next.is_empty();
        out.write_all(&sealer.seal_chunk(&chunk, is_last))?;
        if is_last {
            return Ok(());
        }
        chunk = next;
    }
}

fn next_chunk(plaintext: &mut impl Read) -> io::Result<Zeroizing<Vec<u8>>> {
    // As large as it gets from the start: one that grows leaves copies behind.
    let mut chunk = Zeroizing::new(Vec::with_capacity(CHUNK_SIZE));
    plaintext.take(CHUNK_SIZE as u64).read_to_end(&mut chunk)?;
    Ok(chunk)
}

/// Read the header of the archive in `file`, have `open` make the key of the body, and
/// return what is in it.
pub(super) fn read(
    file: &mut File,
    open: impl FnOnce(&Header) -> Result<Key, ArchiveError>,
) -> Result<Plaintext<'_>, ArchiveError> {
    let len = file.metadata().map_err(|_| ArchiveError::Unreadable)?.len();
    let mut header = Header {
        frame: [0; FRAME_LEN],
        commitment: [0; COMMITMENT_LEN],
    };
    read_all(file, &mut header.frame)?;
    let version = header.frame.strip_prefix(MAGIC.as_slice());
    let version = version.and_then(|rest| rest.first_chunk());
    match u16::from_be_bytes(*version.ok_or(ArchiveError::Damaged)?) {
        VERSION => {}
        newer if newer > VERSION => return Err(ArchiveError::Newer),
        _ => return Err(ArchiveError::Damaged),
    }
    read_all(file, &mut header.commitment)?;
    let sealed_left = len.saturating_sub((FRAME_LEN + COMMITMENT_LEN) as u64);
    Ok(Plaintext {
        opener: StreamOpener::new(&*open(&header)?),
        file,
        sealed_left,
        chunk: Zeroizing::default(),
        at: 0,
        is_unreadable: false,
    })
}

fn read_all(file: &mut File, into: &mut [u8]) -> Result<(), ArchiveError> {
    file.read_exact(into).map_err(|error| {
        if error.kind() == io::ErrorKind::UnexpectedEof {
            ArchiveError::Damaged
        } else {
            ArchiveError::Unreadable
        }
    })
}

/// The content of an archive, decrypted as it is read. Every byte it gives was written by
/// somebody with the passphrase. That there are no more, only its end says.
pub(super) struct Plaintext<'a> {
    file: &'a mut File,
    opener: StreamOpener,
    /// How many bytes of the file are not read yet.
    sealed_left: u64,
    chunk: Zeroizing<Vec<u8>>,
    /// How much of `chunk` was given out.
    at: usize,
    is_unreadable: bool,
}

impl Plaintext<'_> {
    /// How many bytes are left, if the file is whole. `None` if it cannot be.
    pub(super) fn left(&self) -> Option<usize> {
        let chunks = self.sealed_left.div_ceil(SEALED_CHUNK_SIZE as u64);
        let ahead = self.sealed_left.checked_sub(chunks * TAG_LEN as u64)?;
        usize::try_from(ahead)
            .ok()?
            .checked_add(self.chunk.len() - self.at)
    }

    /// Whether the file could not be read, whatever is in it.
    pub(super) fn is_unreadable(&self) -> bool {
        self.is_unreadable
    }

    fn open_next(&mut self) -> io::Result<()> {
        let len = self.sealed_left.min(SEALED_CHUNK_SIZE as u64);
        let mut sealed = vec![0; usize::try_from(len).expect("at most a chunk")];
        self.file.read_exact(&mut sealed).inspect_err(|error| {
            self.is_unreadable = error.kind() != io::ErrorKind::UnexpectedEof;
        })?;
        self.sealed_left -= len;
        let opened = self.opener.open_chunk(&sealed, self.sealed_left == 0);
        self.chunk = Zeroizing::new(opened.map_err(|_| io::ErrorKind::InvalidData)?);
        self.at = 0;
        Ok(())
    }
}

impl Read for Plaintext<'_> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if self.at == self.chunk.len() && self.sealed_left > 0 {
            self.open_next()?;
        }
        let given = (&self.chunk[self.at..]).read(out)?;
        self.at += given;
        Ok(given)
    }
}
