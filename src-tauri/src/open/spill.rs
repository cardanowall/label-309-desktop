//! Content on the disk: the nameless file a large sealed file is decrypted into, and
//! the reading of an open item from its file.
//!
//! ## Why the decrypted file has no name
//!
//! The plaintext must not outlive the preview that shows it, and "delete it when
//! done" is a promise a crash, a power cut, or a forced quit breaks. So the file
//! has no name to be left under: it is removed from its folder the moment it is
//! created and lives only through the open handle. (Windows has no such files.
//! There it keeps its name while it is open, is closed to everyone else, and is
//! marked to be deleted on close.) When the handle goes, whether the preview was
//! closed, the vault was locked, or the process died, the operating system takes
//! the space back.
//!
//! While it exists, its confidentiality at rest is that of the disk it is on:
//! the operating system's full-disk encryption, not an app-level cipher.
//!
//! ## Reading in parts
//!
//! A film is shown while it is read, so [`ContentFile`] reads any part of its file
//! without holding the rest, and several reads at once do not disturb each other. The
//! file was compared with the record as a whole before anything is read from it here.

use std::fs::File;
use std::io::{self, Write};

use crate::disk::Room;

/// How much is written, read or compared at a time: the size of one sealed chunk.
pub const SPILL_CHUNK_BYTES: usize = 64 * 1024;

/// The maximum plaintext bytes a single Range read materializes into one buffer.
/// A satisfiable but huge Range (`bytes=0-`, `bytes=0-<huge>`) over a multi-GiB
/// file would otherwise force one allocation the size of the whole file and OOM
/// the app. A read is bounded to this window; the streaming layer serves a larger
/// requested range as successive bounded reads.
/// 4 MiB is 64 spill chunks: large enough to keep media streaming smooth, small
/// enough that a burst of concurrent previews cannot exhaust memory.
pub const MAX_RESPONSE_WINDOW_BYTES: usize = 4 * 1024 * 1024;

/// A streaming writer that appends decrypted plaintext to a spill as bytes
/// arrive.
///
/// The SDK's streaming unwrap writes decrypted plaintext chunks into this via the
/// [`Write`] impl; the bytes land verbatim (no encryption). Peak memory is O(1):
/// the writer holds no buffer of its own, so even a multi-GiB stream never lands
/// in memory here. Dropping it before [`finish`](Self::finish) discards what was
/// written.
#[derive(Debug)]
pub struct SpillWriter {
    file: File,
    room: Room,
    /// Total plaintext bytes written so far.
    len: u64,
}

impl SpillWriter {
    /// Create an empty spill on the disk that holds the folder of `room`. No entry for
    /// it stays in the folder.
    ///
    /// # Errors
    ///
    /// Returns an I/O error if the file cannot be created.
    pub fn create_in(room: Room) -> io::Result<Self> {
        let file = tempfile::tempfile_in(room.folder())?;
        refuse_named(&file)?;
        Ok(Self { file, room, len: 0 })
    }

    /// Hand the written plaintext over for reading.
    ///
    /// The bytes are not flushed to the disk first: nothing needs them after a
    /// crash, and nothing could find them.
    ///
    /// # Errors
    ///
    /// Returns an I/O error if the file does not hold exactly what was written.
    pub fn finish(self) -> io::Result<ContentFile> {
        let content = ContentFile::of(self.file)?;
        if content.len != self.len {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "the spill does not hold what was written to it",
            ));
        }
        Ok(content)
    }
}

/// Refuse a file that still has a name. Where the system cannot create one
/// without, it is created and removed from its folder, and a removal that failed
/// goes unreported.
#[cfg(unix)]
fn refuse_named(file: &File) -> io::Result<()> {
    use std::os::unix::fs::MetadataExt;
    if file.metadata()?.nlink() == 0 {
        Ok(())
    } else {
        Err(io::Error::other(
            "the spill could not be kept out of its folder",
        ))
    }
}

/// On Windows the file is opened to be deleted on close, which holds however the
/// handle closes, and nobody else can open it meanwhile.
#[cfg(not(unix))]
fn refuse_named(_file: &File) -> io::Result<()> {
    Ok(())
}

impl Write for SpillWriter {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.room.check(self.len, data.len() as u64)?;
        // `write_all` so a short write never silently drops bytes the running hash
        // already folded in; the spill must hold exactly what was hashed.
        self.file.write_all(data)?;
        self.len += data.len() as u64;
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

/// The content of an open item in a file, readable in parts.
///
/// It reads through the handle the content was compared through. A file of the cache
/// may lose its name meanwhile, and a decrypted one never had any: dropping this frees
/// it.
#[derive(Debug)]
pub struct ContentFile {
    file: File,
    len: u64,
}

impl ContentFile {
    /// The content of `file`, which has been compared with its record.
    ///
    /// # Errors
    ///
    /// Returns an I/O error if the size of the file cannot be told.
    pub fn of(file: File) -> io::Result<Self> {
        let len = file.metadata()?.len();
        Ok(Self { file, len })
    }

    /// The total plaintext length.
    #[must_use]
    pub fn len(&self) -> u64 {
        self.len
    }

    /// Whether the plaintext is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Read a bounded plaintext window at `start` within the inclusive request
    /// `[start, end]`. `start`/`end` are validated by the caller (the `stream://`
    /// Range parse) to be in-bounds (`start <= end < len`).
    ///
    /// At most [`MAX_RESPONSE_WINDOW_BYTES`] bytes are returned in one call, so a
    /// huge satisfiable Range never forces a whole-file allocation. When the
    /// requested window exceeds the cap the returned buffer is the bounded prefix
    /// `[start, start + MAX_RESPONSE_WINDOW_BYTES - 1]`; the streaming layer serves
    /// the remainder as further bounded Range reads (and must derive `Content-Range`
    /// from the returned length, not the requested `end`). A window within the cap
    /// is returned in full.
    ///
    /// # Errors
    ///
    /// Returns an I/O error if the window is out of bounds or the read fails.
    pub fn read_window(&self, start: u64, end: u64) -> io::Result<Vec<u8>> {
        if self.len == 0 || start > end || end >= self.len {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "spill read window out of bounds",
            ));
        }
        let want = ((end - start + 1).min(MAX_RESPONSE_WINDOW_BYTES as u64)) as usize;
        let mut out = vec![0u8; want];
        read_exact_at(&self.file, &mut out, start)?;
        Ok(out)
    }
}

/// Fill `buf` from `offset`, leaving no shared cursor for a concurrent read to
/// trip over.
#[cfg(unix)]
fn read_exact_at(file: &File, buf: &mut [u8], offset: u64) -> io::Result<()> {
    std::os::unix::fs::FileExt::read_exact_at(file, buf, offset)
}

/// Fill `buf` from `offset`. Windows moves the file cursor on a positioned read,
/// but every read here names its own offset, so nothing depends on the cursor.
#[cfg(windows)]
fn read_exact_at(file: &File, mut buf: &mut [u8], mut offset: u64) -> io::Result<()> {
    use std::os::windows::fs::FileExt;
    while !buf.is_empty() {
        let read = file.seek_read(buf, offset)?;
        if read == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        buf = &mut buf[read..];
        offset += read as u64;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    /// Write `plaintext` to a fresh spill (in deliberately mis-aligned chunks, as
    /// the SDK may hand them) and return its reader.
    fn round_trip(dir: &TempDir, plaintext: &[u8]) -> ContentFile {
        let mut writer = SpillWriter::create_in(Room::in_folder(dir.path())).unwrap();
        for chunk in plaintext.chunks(7000) {
            writer.write_all(chunk).unwrap();
        }
        let reader = writer.finish().unwrap();
        assert_eq!(reader.len(), plaintext.len() as u64);
        reader
    }

    #[test]
    fn a_large_spill_does_not_take_the_last_of_the_disk() {
        let dir = TempDir::new().unwrap();
        let room = Room::in_folder(dir.path()).on_disk(|_| Ok(0));
        let mut writer = SpillWriter::create_in(room).unwrap();
        let mut written = 0;
        let refused = loop {
            match writer.write(&[0; 1024 * 1024]) {
                Ok(more) => written += more,
                Err(refused) => break refused,
            }
        };
        assert_eq!(refused.kind(), io::ErrorKind::StorageFull);
        assert_eq!(written, 64 * 1024 * 1024);
    }

    #[test]
    fn round_trips_full_window() {
        let dir = TempDir::new().unwrap();
        let plaintext: Vec<u8> = (0..(SPILL_CHUNK_BYTES * 5 / 2))
            .map(|i| (i % 251) as u8)
            .collect();
        let reader = round_trip(&dir, &plaintext);
        assert_eq!(reader.len(), plaintext.len() as u64);
        let whole = reader.read_window(0, plaintext.len() as u64 - 1).unwrap();
        assert_eq!(&whole, &plaintext);
    }

    #[test]
    fn read_window_caps_a_huge_request_to_the_response_max() {
        let dir = TempDir::new().unwrap();
        // A spill just over the per-response cap, so a whole-file request must be
        // served as a bounded prefix rather than one whole-spill allocation.
        let len = MAX_RESPONSE_WINDOW_BYTES + 1234;
        let plaintext: Vec<u8> = (0..len).map(|i| (i % 251) as u8).collect();
        let reader = round_trip(&dir, &plaintext);

        // The satisfiable-but-huge window (the whole file) yields only the bounded
        // prefix in one call — the cap, never the whole spill.
        let head = reader.read_window(0, len as u64 - 1).unwrap();
        assert_eq!(head.len(), MAX_RESPONSE_WINDOW_BYTES);
        assert_eq!(&head[..], &plaintext[..MAX_RESPONSE_WINDOW_BYTES]);

        // The remainder is served by the streaming layer's following bounded read.
        let start = MAX_RESPONSE_WINDOW_BYTES as u64;
        let rest = reader.read_window(start, len as u64 - 1).unwrap();
        assert_eq!(rest.len(), len - MAX_RESPONSE_WINDOW_BYTES);
        assert_eq!(&rest[..], &plaintext[MAX_RESPONSE_WINDOW_BYTES..]);
    }

    #[test]
    fn random_access_reads_exactly_the_window() {
        let dir = TempDir::new().unwrap();
        let plaintext: Vec<u8> = (0..(SPILL_CHUNK_BYTES * 3 + 123))
            .map(|i| (i % 256) as u8)
            .collect();
        let reader = round_trip(&dir, &plaintext);

        // A window wholly inside the file.
        let a = reader.read_window(100, 200).unwrap();
        assert_eq!(&a, &plaintext[100..=200]);

        // A window straddling a chunk boundary (no special handling — it is a plain
        // read, but the boundary is where a block scheme would have mattered).
        let lo = SPILL_CHUNK_BYTES as u64 - 10;
        let hi = SPILL_CHUNK_BYTES as u64 + 10;
        let b = reader.read_window(lo, hi).unwrap();
        assert_eq!(&b, &plaintext[lo as usize..=hi as usize]);

        // The tail.
        let last = plaintext.len() as u64 - 1;
        let c = reader.read_window(last - 5, last).unwrap();
        assert_eq!(&c, &plaintext[plaintext.len() - 6..]);
    }

    #[test]
    fn empty_plaintext_round_trips_and_any_read_is_out_of_bounds() {
        let dir = TempDir::new().unwrap();
        let reader = round_trip(&dir, b"");
        assert_eq!(reader.len(), 0);
        assert!(reader.is_empty());
        assert!(reader.read_window(0, 0).is_err());
    }

    #[test]
    fn out_of_bounds_window_errors() {
        let dir = TempDir::new().unwrap();
        let reader = round_trip(&dir, b"hello world");
        // end past the last byte.
        assert!(reader.read_window(0, 11).is_err());
        // start past end.
        assert!(reader.read_window(5, 4).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn the_spill_is_never_listed_in_its_folder() {
        // The plaintext has no name while it is written, while it is read, or
        // afterwards, so no way of ending the process can leave it behind.
        let dir = TempDir::new().unwrap();
        let entries = || std::fs::read_dir(dir.path()).unwrap().count();

        let mut writer = SpillWriter::create_in(Room::in_folder(dir.path())).unwrap();
        writer.write_all(b"secret plaintext").unwrap();
        assert_eq!(entries(), 0, "while it is written");

        let reader = writer.finish().unwrap();
        assert_eq!(entries(), 0, "while it is read");
        assert_eq!(reader.read_window(7, 15).unwrap(), b"plaintext");

        drop(reader);
        assert_eq!(entries(), 0, "after it is closed");
    }

    #[cfg(unix)]
    #[test]
    fn a_file_that_kept_its_name_is_not_written_to() {
        let dir = TempDir::new().unwrap();
        let named = File::create(dir.path().join("spill")).unwrap();
        assert!(refuse_named(&named).is_err());
        std::fs::remove_file(dir.path().join("spill")).unwrap();
        assert!(refuse_named(&named).is_ok());
    }

    #[test]
    fn concurrent_reads_do_not_disturb_each_other() {
        let dir = TempDir::new().unwrap();
        let plaintext: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
        let reader = round_trip(&dir, &plaintext);
        std::thread::scope(|scope| {
            for worker in 0..4u64 {
                let (reader, plaintext) = (&reader, &plaintext);
                scope.spawn(move || {
                    for step in 0..200u64 {
                        let start = (worker * 40_000 + step * 97) % 190_000;
                        let end = start + 4_000;
                        let window = reader.read_window(start, end).unwrap();
                        assert_eq!(window, plaintext[start as usize..=end as usize]);
                    }
                });
            }
        });
    }
}
