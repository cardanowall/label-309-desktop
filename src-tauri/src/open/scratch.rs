//! The files an open works on: the copy a download is written to, and the
//! decrypted content.
//!
//! They are in the cache folder, beside the ciphertext cache, so a copy that
//! opened is moved there by a rename. Only a downloaded copy, which anybody can
//! download, ever has a name here. The decrypted content is nameless (see
//! [`crate::open::spill`]), so whatever a crash leaves in this folder is no
//! secret.

use std::collections::{HashSet, VecDeque};
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use cardanowall::verifier::DownloadTarget;

use crate::cache::CiphertextCache;
use crate::disk::Room;
use crate::downloads::MAX_RUNNING;
use crate::open::spill::SpillWriter;
use crate::open::MAX_FILE_BYTES;

/// The scratch sub-directory of the cache folder.
pub const OPEN_SCRATCH_DIR: &str = "open-scratch";

/// The file extension of a download.
const PART_EXT: &str = "part";

/// Where an open stages its files.
#[derive(Debug)]
pub struct OpenScratch {
    room: Room,
    /// The names of the downloads somebody works on or will go on with.
    in_use: InUse,
    /// What the latest downloads that broke off left, the oldest first.
    unfinished: Mutex<VecDeque<Unfinished>>,
}

type InUse = Arc<Mutex<HashSet<PathBuf>>>;

/// The copy a download that broke off left.
#[derive(Debug)]
struct Unfinished {
    /// The addresses it is of.
    uris: Vec<String>,
    file: ScratchFile,
    len: u64,
}

impl OpenScratch {
    /// Open (creating if absent) the scratch directory in `cache_dir`.
    ///
    /// # Errors
    ///
    /// Returns an I/O error if the directory cannot be created.
    pub fn new(cache_dir: &Path) -> io::Result<Self> {
        let root = cache_dir.join(OPEN_SCRATCH_DIR);
        std::fs::create_dir_all(&root)?;
        Ok(Self {
            room: Room::in_folder(&root),
            in_use: Arc::default(),
            unfinished: Mutex::default(),
        })
    }

    /// The same folder on a disk that says `free` of itself.
    #[cfg(test)]
    #[must_use]
    pub fn on_disk(mut self, free: fn(&Path) -> io::Result<u64>) -> Self {
        self.room = self.room.on_disk(free);
        self
    }

    /// The file to download `uris` to. It holds what an earlier download of the same
    /// addresses had when it broke off, and is empty otherwise.
    ///
    /// # Errors
    ///
    /// Returns an I/O error if the file cannot be created.
    pub fn file_for(&self, uris: &[String]) -> io::Result<ScratchFile> {
        match take(&mut self.unfinished(), &sorted(uris)) {
            Some(left) => Ok(left.file),
            None => self.new_file(),
        }
    }

    /// How large a file here that has `written` bytes may become.
    #[must_use]
    pub fn limit_for(&self, written: u64) -> u64 {
        self.room.limit_for(written)
    }

    /// Keep what a download of `uris` that broke off has got, so that the next one
    /// goes on from there.
    ///
    /// A connection that fails ends every download at once, so as many are kept as can
    /// run together. The oldest go first when there are more, or when they take more
    /// room than one file may.
    pub fn keep_unfinished(&self, uris: &[String], mut file: ScratchFile) {
        // Without its size it cannot be counted.
        let Ok(len) = file.file().metadata().map(|meta| meta.len()) else {
            return;
        };
        let uris = sorted(uris);
        let mut kept = self.unfinished();
        take(&mut kept, &uris);
        kept.push_back(Unfinished { uris, file, len });
        let total = |kept: &VecDeque<Unfinished>| kept.iter().map(|one| one.len).sum::<u64>();
        while kept.len() > MAX_RUNNING || (kept.len() > 1 && total(&kept) > MAX_FILE_BYTES) {
            kept.pop_front();
        }
    }

    /// The first `count` bytes of what a download of `uris` that broke off has got.
    /// `None` when there are not so many.
    #[must_use]
    pub fn beginning_of_unfinished(&self, uris: &[String], count: usize) -> Option<Vec<u8>> {
        let uris = sorted(uris);
        let mut kept = self.unfinished();
        let file = kept.iter_mut().find(|one| one.uris == uris)?.file.file();
        let mut beginning = vec![0; count];
        file.seek(SeekFrom::Start(0)).ok()?;
        file.read_exact(&mut beginning).ok()?;
        Some(beginning)
    }

    /// How many bytes downloads that broke off left.
    #[must_use]
    pub fn unfinished_size(&self) -> u64 {
        self.unfinished().iter().map(|one| one.len).sum()
    }

    /// Delete what downloads that broke off left.
    pub fn forget_unfinished(&self) {
        self.unfinished().clear();
    }

    /// A new, empty file for a download.
    fn new_file(&self) -> io::Result<ScratchFile> {
        let name = format!("{}.{PART_EXT}", uuid::Uuid::new_v4().simple());
        let path = self.room.folder().join(name);
        lock(&self.in_use).insert(path.clone());
        let name = Name {
            path,
            in_use: Arc::clone(&self.in_use),
        };
        // Readable as well: what was written is read back to be compared.
        let file = File::options()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&name.path)?;
        Ok(ScratchFile {
            file,
            name,
            room: self.room.clone(),
        })
    }

    /// A new, empty file for decrypted content.
    ///
    /// # Errors
    ///
    /// Returns an I/O error if the file cannot be created.
    pub fn spill(&self) -> io::Result<SpillWriter> {
        SpillWriter::create_in(self.room.clone())
    }

    /// Delete the files nobody works on: what a crash or an exit left here, and what
    /// could not be deleted when it was due. The claimed data folder means that no other
    /// process is using it.
    ///
    /// # Errors
    ///
    /// Returns an I/O error if the folder cannot be read or a downloaded copy cannot be
    /// deleted. All the others are deleted all the same.
    pub fn sweep(&self) -> io::Result<()> {
        // No download begins meanwhile.
        let in_use = lock(&self.in_use);
        let mut outcome = Ok(());
        for entry in std::fs::read_dir(self.room.folder())? {
            let path = entry?.path();
            if in_use.contains(&path) {
                continue;
            }
            let removed = std::fs::remove_file(&path);
            // Any other file is decrypted content on a system that has no nameless
            // files. While an item is open it cannot be deleted, and then it need not be.
            if path.extension().is_some_and(|ext| ext == PART_EXT) {
                outcome = outcome.and(removed);
            }
        }
        outcome
    }

    fn unfinished(&self) -> MutexGuard<'_, VecDeque<Unfinished>> {
        lock(&self.unfinished)
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().expect("open-scratch Mutex poisoned")
}

/// Take the copy of `uris`, as [`sorted`] gives them, out of `kept`.
fn take(kept: &mut VecDeque<Unfinished>, uris: &[String]) -> Option<Unfinished> {
    let at = kept.iter().position(|one| one.uris == uris)?;
    kept.remove(at)
}

/// The addresses of one file, however a download ordered them.
fn sorted(uris: &[String]) -> Vec<String> {
    let mut sorted = uris.to_vec();
    sorted.sort();
    sorted
}

/// A file a download is written to. It is deleted when this is dropped, unless it was
/// moved into the cache.
#[derive(Debug)]
pub struct ScratchFile {
    file: File,
    name: Name,
    room: Room,
}

impl ScratchFile {
    /// The file itself.
    pub fn file(&mut self) -> &mut File {
        &mut self.file
    }

    /// Move the file into `cache` as the copy of `uri`, and hand its content over. If
    /// the cache does not take it, the content is there all the same.
    pub fn keep_in(self, cache: &CiphertextCache, uri: &str) -> File {
        // A copy that is not kept costs another download, nothing more.
        let _ = cache.keep(uri, &self.name.path);
        self.file
    }
}

impl DownloadTarget for ScratchFile {
    fn write_all_at(&mut self, piece: &[u8], position: u64) -> io::Result<()> {
        self.room.check(position, piece.len() as u64)?;
        self.file.write_all_at(piece, position)
    }

    fn truncate(&mut self, length: u64) -> io::Result<()> {
        self.file.truncate(length)
    }

    fn read_at(&mut self, buffer: &mut [u8], position: u64) -> io::Result<usize> {
        DownloadTarget::read_at(&mut self.file, buffer, position)
    }
}

/// The name of a scratch file. No other file ever has the same one, so deleting it
/// after the file was moved away deletes nothing. If it cannot be deleted now, it is in
/// nobody's use from here on and [`OpenScratch::sweep`] deletes it.
#[derive(Debug)]
struct Name {
    path: PathBuf,
    in_use: InUse,
}

impl Drop for Name {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
        lock(&self.in_use).remove(&self.path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use tempfile::TempDir;

    fn uris(of: &str) -> Vec<String> {
        vec![format!("ar://{}", of.repeat(43))]
    }

    fn files(dir: &TempDir) -> usize {
        std::fs::read_dir(dir.path().join(OPEN_SCRATCH_DIR))
            .unwrap()
            .count()
    }

    fn written(scratch: &OpenScratch, uris: &[String]) -> u64 {
        let mut file = scratch.file_for(uris).unwrap();
        file.file().metadata().unwrap().len()
    }

    #[test]
    fn a_download_goes_on_only_from_a_copy_of_its_own_addresses() {
        let dir = TempDir::new().unwrap();
        let scratch = OpenScratch::new(dir.path()).unwrap();
        let mut file = scratch.file_for(&uris("a")).unwrap();
        file.file().write_all(b"half of it").unwrap();
        scratch.keep_unfinished(&uris("a"), file);

        assert_eq!(written(&scratch, &uris("b")), 0);
        assert_eq!(written(&scratch, &uris("a")), 10);
        // It was handed over, and the download it was handed to dropped it.
        assert_eq!(written(&scratch, &uris("a")), 0);
        assert_eq!(files(&dir), 0);
    }

    #[test]
    fn downloads_that_break_off_together_all_go_on_and_older_ones_make_room() {
        let dir = TempDir::new().unwrap();
        let scratch = OpenScratch::new(dir.path()).unwrap();
        let break_off = |of: &str, len: u64| {
            let file = scratch.file_for(&uris(of)).unwrap();
            crate::fixtures::stretch(&file.name.path, len);
            scratch.keep_unfinished(&uris(of), file);
        };
        let left = |of| scratch.beginning_of_unfinished(&uris(of), 5).is_some();
        for of in ["a", "b", "c"] {
            break_off(of, 5);
        }
        assert!(left("a") && left("b") && left("c"));
        // Breaking off once more, it is the latest.
        break_off("a", 6);
        break_off("d", 5);
        assert!(left("a") && !left("b") && left("c") && left("d"));

        // One that takes all the room there is stays alone.
        break_off("e", MAX_FILE_BYTES);
        assert!(left("e"));
        assert_eq!(files(&dir), 1);
        assert_eq!(scratch.unfinished_size(), MAX_FILE_BYTES);
        scratch.forget_unfinished();
        assert_eq!(files(&dir), 0);
    }

    #[test]
    fn sweeping_deletes_what_nobody_works_on() {
        let dir = TempDir::new().unwrap();
        let scratch = OpenScratch::new(dir.path()).unwrap();
        let running = scratch.file_for(&uris("a")).unwrap();
        let file = scratch.file_for(&uris("b")).unwrap();
        scratch.keep_unfinished(&uris("b"), file);
        for left in ["left by a crash.part", "decrypted, before a power cut"] {
            std::fs::write(dir.path().join(OPEN_SCRATCH_DIR).join(left), b"left").unwrap();
        }
        scratch.sweep().unwrap();
        assert!(running.name.path.exists());
        assert_eq!(files(&dir), 2, "the running one and the unfinished one");

        // What cannot be deleted is told of, whatever it is.
        let stuck = dir.path().join(OPEN_SCRATCH_DIR).join("stuck.part");
        std::fs::create_dir(stuck).unwrap();
        assert!(scratch.sweep().is_err());
    }
}
