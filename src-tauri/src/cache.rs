//! The copies of published files this device keeps, so that opening a file again
//! downloads nothing.
//!
//! A copy is kept as it was published, under the address it was downloaded from: a
//! sealed file stays sealed. Decrypted content never comes here. The name of the file is
//! the hash of the address, so identities and records that name the same address share
//! one copy.
//!
//! Only a copy that opened is kept ([`CiphertextCache::keep`]), and whoever opens it
//! again checks it again. So a copy the disk damaged is found out and downloaded anew,
//! and nothing here needs to survive a crash.
//!
//! ## Size
//!
//! The copies together never take more than [`DEFAULT_MAX_CACHE_BYTES`]. The ones that
//! were not read for the longest time make room for a new one, and a file larger than
//! that is not kept at all.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::SystemTime;

use sha2::{Digest, Sha256};

/// The cache directory name under the app config dir.
const CACHE_DIR: &str = "ciphertext-cache";
/// The cached-file extension.
const CACHE_EXT: &str = "bin";

/// How much the cache may hold, in bytes (8 GiB): several recent files of gigabytes, and
/// never the whole disk.
const DEFAULT_MAX_CACHE_BYTES: u64 = 8 * 1024 * 1024 * 1024;

/// Which copy of an address the cache had when it was opened. Another one that took its
/// place since is told apart by when it was written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CopyVersion {
    /// How many bytes it has.
    pub len: u64,
    written: Option<SystemTime>,
}

impl CopyVersion {
    fn of(meta: &fs::Metadata) -> Self {
        Self {
            len: meta.len(),
            written: meta.modified().ok(),
        }
    }
}

/// A copy the cache had.
#[derive(Debug)]
pub struct CachedCopy {
    /// Its bytes, from the first on. They stay readable when the copy is deleted.
    pub file: fs::File,
    /// Which copy it is.
    pub version: CopyVersion,
}

/// A filesystem ciphertext cache rooted under the app config dir.
///
/// Clones share one lock for making room.
#[derive(Clone, Debug)]
pub struct CiphertextCache {
    root: PathBuf,
    /// How much the entries may take together.
    max_bytes: u64,
    /// Held while room is made and the new entry is moved in, so that two entries kept
    /// at once do not both count on the same room. Nothing that is done under it takes
    /// another lock.
    write_lock: Arc<Mutex<()>>,
}

impl CiphertextCache {
    /// Open (creating if absent) the cache under `config_dir`, with the default
    /// size budget ([`DEFAULT_MAX_CACHE_BYTES`]).
    ///
    /// # Errors
    ///
    /// Returns an I/O error if the cache directory cannot be created.
    pub fn new(config_dir: &Path) -> io::Result<Self> {
        let root = config_dir.join(CACHE_DIR);
        fs::create_dir_all(&root)?;
        Ok(Self {
            root,
            max_bytes: DEFAULT_MAX_CACHE_BYTES,
            write_lock: Arc::new(Mutex::new(())),
        })
    }

    /// The same cache with room for `max_bytes`.
    #[cfg(test)]
    #[must_use]
    pub fn with_max_bytes(mut self, max_bytes: u64) -> Self {
        self.max_bytes = max_bytes;
        self
    }

    /// The on-disk path for a URI (`root/hex(sha256(uri)).bin`).
    fn path_for(&self, uri: &str) -> PathBuf {
        let digest = Sha256::digest(uri.as_bytes());
        let name = format!("{}.{CACHE_EXT}", hex_lower(&digest));
        self.root.join(name)
    }

    /// Move the file at `staged`, a copy of `uri` that opened, into the cache, and say
    /// whether it is kept. One larger than the whole cache is not. A file that is not
    /// kept stays where it is.
    ///
    /// `staged` has to be on the disk of the cache: the move is a rename, so nobody ever
    /// finds half a copy.
    ///
    /// # Errors
    ///
    /// Returns an I/O error on any filesystem failure.
    pub fn keep(&self, uri: &str, staged: &Path) -> io::Result<bool> {
        let len = staged.metadata()?.len();
        if len > self.max_bytes {
            return Ok(false);
        }
        let _guard = self.lock();
        let path = self.path_for(uri);
        self.make_room(len, &path)?;
        fs::rename(staged, &path)?;
        Ok(true)
    }

    /// Delete the entries that were not read for the longest time until `len` more bytes
    /// fit, which are no more than the cache may hold. Called under the lock.
    ///
    /// They are for the entry at `path`. If there is one already, it stays until the new
    /// one takes its place, and needs no room beside it.
    ///
    /// An entry that is gone already has made its room. One that cannot be looked at or
    /// deleted has not, so that error is returned instead of a room that is not there.
    fn make_room(&self, len: u64, path: &Path) -> io::Result<()> {
        let mut entries: Vec<(PathBuf, u64, SystemTime)> = Vec::new();
        let mut total: u64 = 0;
        for entry in self.cache_files()? {
            if entry.path() == path {
                continue;
            }
            let meta = match entry.metadata() {
                Ok(meta) => meta,
                Err(err) if err.kind() == io::ErrorKind::NotFound => continue,
                Err(err) => return Err(err),
            };
            total = total.saturating_add(meta.len());
            // A disk may not note when a file was read.
            let touched = meta
                .accessed()
                .or_else(|_| meta.modified())
                .unwrap_or(SystemTime::UNIX_EPOCH);
            entries.push((entry.path(), meta.len(), touched));
        }
        entries.sort_by_key(|(_, _, touched)| *touched);
        for (path, freed, _) in entries {
            if total.saturating_add(len) <= self.max_bytes {
                break;
            }
            remove_entry(&path)?;
            total = total.saturating_sub(freed);
        }
        Ok(())
    }

    /// Open the copy of `uri`, or `None` if there is none. One that cannot be read is as
    /// good as none: the file is still where it was published.
    #[must_use]
    pub fn open_read(&self, uri: &str) -> Option<CachedCopy> {
        let file = fs::File::open(self.path_for(uri)).ok()?;
        let meta = file.metadata().ok()?;
        let version = CopyVersion::of(&meta);
        meta.is_file().then_some(CachedCopy { file, version })
    }

    /// Put `bytes` into the cache as the copy of `uri`.
    #[cfg(test)]
    pub(crate) fn put(&self, uri: &str, bytes: &[u8]) -> bool {
        let staged = self.root.join("staged");
        fs::write(&staged, bytes).unwrap();
        let kept = self.keep(uri, &staged).unwrap();
        if !kept {
            fs::remove_file(&staged).unwrap();
        }
        kept
    }

    /// The bytes of the copy of `uri`, if there is one.
    #[cfg(test)]
    pub(crate) fn bytes_of(&self, uri: &str) -> Option<Vec<u8>> {
        self.open_read(uri)?;
        Some(fs::read(self.path_for(uri)).unwrap())
    }

    /// Where the copy of `uri` is.
    #[cfg(test)]
    pub(crate) fn path_of(&self, uri: &str) -> PathBuf {
        self.path_for(uri)
    }

    /// Delete the copy of `uri` if it is still this `version` of it. Somebody else may
    /// have put a good one in its place since it was read.
    ///
    /// # Errors
    ///
    /// Returns an I/O error if it is there and cannot be deleted.
    pub fn remove(&self, uri: &str, version: CopyVersion) -> io::Result<()> {
        let _guard = self.lock();
        let path = self.path_for(uri);
        match fs::metadata(&path) {
            Ok(meta) if CopyVersion::of(&meta) == version => remove_entry(&path),
            Err(err) if err.kind() != io::ErrorKind::NotFound => Err(err),
            _ => Ok(()),
        }
    }

    fn lock(&self) -> MutexGuard<'_, ()> {
        self.write_lock.lock().expect("cache write-lock poisoned")
    }

    /// Clear the whole cache (remove the directory and recreate it empty).
    ///
    /// # Errors
    ///
    /// Returns an I/O error on a filesystem failure.
    pub fn clear_all(&self) -> io::Result<()> {
        let _guard = self.lock();
        if self.root.exists() {
            fs::remove_dir_all(&self.root)?;
        }
        fs::create_dir_all(&self.root)?;
        Ok(())
    }

    /// The total size of the cache in bytes (sum of cached-file lengths).
    ///
    /// # Errors
    ///
    /// Returns an I/O error if the directory cannot be walked.
    pub fn total_size(&self) -> io::Result<u64> {
        let _guard = self.lock();
        let mut total = 0u64;
        for entry in self.cache_files()? {
            total += entry.metadata()?.len();
        }
        Ok(total)
    }

    /// The cache-file directory entries (every `*.bin`, ignoring temps).
    fn cache_files(&self) -> io::Result<Vec<fs::DirEntry>> {
        let mut files = Vec::new();
        for entry in fs::read_dir(&self.root)? {
            let entry = entry?;
            let is_copy = entry.path().extension().is_some_and(|ext| ext == CACHE_EXT);
            if is_copy && entry.file_type()?.is_file() {
                files.push(entry);
            }
        }
        Ok(files)
    }
}

/// Remove an entry. One that is gone already is removed.
fn remove_entry(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// Lowercase-hex encoding of a byte slice.
fn hex_lower(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push(char::from_digit((b >> 4) as u32, 16).unwrap());
        s.push(char::from_digit((b & 0x0f) as u32, 16).unwrap());
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn temp_cache() -> (TempDir, CiphertextCache) {
        let dir = TempDir::new().expect("temp dir");
        let cache = CiphertextCache::new(dir.path()).expect("cache");
        (dir, cache)
    }

    #[test]
    fn a_kept_copy_is_read_back_until_it_is_removed() {
        let (_dir, cache) = temp_cache();
        assert!(cache.open_read("ar://a").is_none());
        assert!(cache.put("ar://a", b"sealed-bytes"));
        let CachedCopy { mut file, version } = cache.open_read("ar://a").expect("kept");
        let mut read = Vec::new();
        io::Read::read_to_end(&mut file, &mut read).unwrap();
        assert_eq!(read, b"sealed-bytes");
        assert_eq!(version.len, 12);

        cache.remove("ar://a", version).unwrap();
        cache.remove("ar://a", version).unwrap();
        assert!(cache.open_read("ar://a").is_none());
    }

    #[test]
    fn only_the_copy_that_was_read_is_removed() {
        let (_dir, cache) = temp_cache();
        assert!(cache.put("ar://a", b"a damaged one"));
        let damaged = cache.open_read("ar://a").expect("kept").version;
        // Somebody else found it damaged as well, and has replaced it.
        std::thread::sleep(std::time::Duration::from_millis(20));
        assert!(cache.put("ar://a", b"the right one"));
        cache.remove("ar://a", damaged).unwrap();
        assert_eq!(cache.bytes_of("ar://a").unwrap(), b"the right one");
    }

    #[test]
    fn a_new_copy_takes_the_place_of_the_old_one_and_needs_no_room_beside_it() {
        let (_dir, cache) = temp_cache();
        let cache = cache.with_max_bytes(25);
        assert!(cache.put("ar://other", b"0123456789"));
        assert!(cache.put("ar://a", b"0123456789"));
        assert!(cache.put("ar://a", b"another ten!"));
        assert_eq!(cache.bytes_of("ar://a").unwrap(), b"another ten!");
        assert!(cache.bytes_of("ar://other").is_some());
        assert_eq!(cache.total_size().unwrap(), 22);
    }

    #[cfg(unix)]
    #[test]
    fn a_copy_that_cannot_be_replaced_stays() {
        use std::os::unix::fs::PermissionsExt;

        let (dir, cache) = temp_cache();
        assert!(cache.put("ar://a", b"the only one"));
        let staged = dir.path().join("staged");
        fs::write(&staged, b"another one").unwrap();
        let original = fs::metadata(&cache.root).unwrap().permissions();
        fs::set_permissions(&cache.root, fs::Permissions::from_mode(0o555)).unwrap();
        let kept = cache.keep("ar://a", &staged);
        fs::set_permissions(&cache.root, original).unwrap();
        assert!(kept.is_err());
        assert_eq!(cache.bytes_of("ar://a").unwrap(), b"the only one");
    }

    #[test]
    fn clearing_removes_everything() {
        let (_dir, cache) = temp_cache();
        cache.put("ar://a", b"aaa");
        cache.put("ar://b", b"bbb");
        assert_eq!(cache.total_size().unwrap(), 6);
        cache.clear_all().unwrap();
        assert_eq!(cache.total_size().unwrap(), 0);
        assert!(cache.open_read("ar://a").is_none());
    }

    #[test]
    fn a_copy_larger_than_the_cache_is_not_kept_and_evicts_nothing() {
        let (dir, cache) = temp_cache();
        let cache = cache.with_max_bytes(8);
        assert!(cache.put("ar://a", b"small"));
        let staged = dir.path().join("large");
        fs::write(&staged, b"this one exceeds the budget").unwrap();
        assert!(!cache.keep("ar://large", &staged).unwrap());
        assert!(staged.exists(), "it is still its owner's");
        assert!(cache.open_read("ar://large").is_none());
        assert!(!cache.keep("ar://a", &staged).unwrap());
        assert_eq!(cache.bytes_of("ar://a").unwrap(), b"small");
    }

    #[test]
    fn the_copy_read_longest_ago_makes_room() {
        let (_dir, cache) = temp_cache();
        let cache = cache.with_max_bytes(25);
        for (uri, age) in [("ar://a", 20), ("ar://b", 30)] {
            assert!(cache.put(uri, b"0123456789"));
            let read = SystemTime::now() - std::time::Duration::from_secs(age);
            let times = fs::FileTimes::new().set_accessed(read);
            let file = fs::File::options()
                .write(true)
                .open(cache.path_of(uri))
                .unwrap();
            file.set_times(times).unwrap();
        }
        assert!(cache.put("ar://c", b"0123456789"));
        assert!(cache.open_read("ar://a").is_some());
        assert!(cache.open_read("ar://b").is_none());
        assert!(cache.open_read("ar://c").is_some());
    }
}
