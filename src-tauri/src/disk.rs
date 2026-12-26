//! Room on the disk.
//!
//! A downloaded or sealed file may have many gigabytes. A computer whose disk is full to
//! the last byte stops working in ways that have nothing to do with this app, so a large
//! file is given up while there is still room for everything else. What counts is what
//! the system says is free: it knows of every other file, also of those that lost their
//! name and are still open.

use std::io;
use std::path::{Path, PathBuf};

/// What a large file leaves free.
const KEEP_FREE_BYTES: u64 = if cfg!(test) { 0 } else { 1024 * 1024 * 1024 };

/// A file of up to this size may take what there is.
const SMALL_FILE_BYTES: u64 = 64 * 1024 * 1024;

/// The room on the disk that holds a folder.
#[derive(Debug, Clone)]
pub struct Room {
    folder: PathBuf,
    /// How much of the disk is free.
    free: fn(&Path) -> io::Result<u64>,
}

impl Room {
    /// The room for files in `folder`.
    #[must_use]
    pub fn in_folder(folder: &Path) -> Self {
        Self {
            folder: folder.to_path_buf(),
            free: |folder| fs4::available_space(folder),
        }
    }

    /// The folder.
    #[must_use]
    pub fn folder(&self) -> &Path {
        &self.folder
    }

    /// The same folder on a disk that says `free` of itself.
    #[cfg(test)]
    #[must_use]
    pub fn on_disk(self, free: fn(&Path) -> io::Result<u64>) -> Self {
        Self { free, ..self }
    }

    /// How large a file that has `written` bytes may become. Unlimited on a disk that does
    /// not say how much of it is free: it is written to until it refuses.
    #[must_use]
    pub fn limit_for(&self, written: u64) -> u64 {
        let large = self.left_for_large().saturating_add(written);
        large.max(SMALL_FILE_BYTES)
    }

    /// Whether a file that has `written` bytes may get `more`.
    ///
    /// # Errors
    ///
    /// [`io::ErrorKind::StorageFull`] when it may not.
    pub fn check(&self, written: u64, more: u64) -> io::Result<()> {
        if written.saturating_add(more) <= SMALL_FILE_BYTES || more <= self.left_for_large() {
            Ok(())
        } else {
            Err(io::ErrorKind::StorageFull.into())
        }
    }

    /// Whether `more` bytes can be written that the user has not asked for just now, like the
    /// records that are read from a gateway. Of these there is no end, so however few come at
    /// once, they leave as much free as a large file.
    #[must_use]
    pub fn has_for_more(&self, more: u64) -> bool {
        more <= self.left_for_large()
    }

    fn left_for_large(&self) -> u64 {
        (self.free)(&self.folder).map_or(u64::MAX, |free| free.saturating_sub(KEEP_FREE_BYTES))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn a_large_file_leaves_some_of_the_disk_free_and_a_small_one_takes_what_there_is() {
        let dir = TempDir::new().unwrap();
        let room = Room::in_folder(dir.path());
        assert!(room.check(SMALL_FILE_BYTES, 1).is_ok());
        assert!(room.check(0, u64::MAX).is_err());
        assert!(room.limit_for(0) < u64::MAX);

        let full = room.clone().on_disk(|_| Ok(0));
        assert_eq!(full.limit_for(0), SMALL_FILE_BYTES);
        assert_eq!(full.limit_for(5), SMALL_FILE_BYTES);
        assert_eq!(full.limit_for(u64::MAX), u64::MAX);
        assert!(full.check(SMALL_FILE_BYTES - 1, 1).is_ok());
        let refused = full.check(SMALL_FILE_BYTES, 1).unwrap_err();
        assert_eq!(refused.kind(), io::ErrorKind::StorageFull);

        let silent = room.on_disk(|_| Err(io::ErrorKind::Unsupported.into()));
        assert_eq!(silent.limit_for(5), u64::MAX);
        assert!(silent.check(0, u64::MAX).is_ok());
    }
}
