//! One process per data folder.
//!
//! The vault and the database are written by code that assumes it is the only
//! writer: a vault change rewrites the whole file from the unlocked session,
//! startup removes leftovers of the previous run, and an unfinished publication
//! that no job in this process works on is taken for an interrupted one. A second
//! process over the same folder breaks every one of these, so nothing in the
//! folder can be opened except through a [`DataFolder`], and only one process
//! holds one.
//!
//! The claim is an operating-system lock on a file, not the existence of that
//! file. The system drops it when the process ends, however it ends, so a crash
//! never leaves the folder claimed by nobody.

use std::fs::{File, TryLockError};
use std::io;
use std::path::Path;
use std::time::{Duration, Instant};

use crate::paths::AppPaths;

/// The file the lock is taken on. It stays in the folder, empty.
const LOCK_FILE: &str = "in-use.lock";

/// How long the claim waits for a process that is ending. When the app restarts, the next
/// one begins while the one before is still closing, which may take that one
/// [`EXIT_LIMIT`](crate::startup::EXIT_LIMIT) and a little more.
const LEAVING_LIMIT: Duration = Duration::from_secs(5);

/// The app's folders, claimed for this process. Dropping it releases them.
#[derive(Debug)]
pub struct DataFolder {
    paths: AppPaths,
    _claim: File,
}

/// Why a data folder could not be claimed.
#[derive(Debug)]
pub enum ClaimError {
    /// Another process holds it.
    Held,
    /// The folder or its lock file could not be created, or could not be locked.
    Io(io::Error),
}

impl std::fmt::Display for ClaimError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Held => f.write_str("another process is using the data folder"),
            Self::Io(err) => write!(f, "the data folder cannot be used: {err}"),
        }
    }
}

impl std::error::Error for ClaimError {}

impl DataFolder {
    /// Create the folders if needed and claim them for this process. If another one has
    /// them, it may be about to end, so this waits for a moment.
    ///
    /// # Errors
    ///
    /// [`ClaimError::Held`] when another process has them, and
    /// [`ClaimError::Io`] when they cannot be created, or when the disk does not
    /// support locks.
    pub fn claim(paths: &AppPaths) -> Result<Self, ClaimError> {
        paths.create().map_err(ClaimError::Io)?;
        let file = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(paths.data().join(LOCK_FILE))
            .map_err(ClaimError::Io)?;
        let begun = Instant::now();
        loop {
            match file.try_lock() {
                Ok(()) => {
                    return Ok(Self {
                        paths: paths.clone(),
                        _claim: file,
                    })
                }
                Err(TryLockError::WouldBlock) if begun.elapsed() < LEAVING_LIMIT => {
                    std::thread::sleep(Duration::from_millis(20));
                }
                Err(TryLockError::WouldBlock) => return Err(ClaimError::Held),
                Err(TryLockError::Error(err)) => return Err(ClaimError::Io(err)),
            }
        }
    }

    /// The folder for what cannot be fetched again.
    #[must_use]
    pub fn data(&self) -> &Path {
        self.paths.data()
    }

    /// The folder for what can.
    #[must_use]
    pub fn cache(&self) -> &Path {
        self.paths.cache()
    }

    /// Whether `path` is in one of the two folders, by whatever way it leads there.
    #[must_use]
    pub fn holds(&self, path: &Path) -> bool {
        let real = |folder: &Path| folder.canonicalize().ok();
        path.parent().and_then(real).is_some_and(|folder| {
            let own = [self.data(), self.cache()].into_iter().filter_map(real);
            own.into_iter().any(|own| folder.starts_with(own))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths_in(dir: &Path) -> AppPaths {
        AppPaths::new(dir.join("data"), dir.join("cache"))
    }

    #[test]
    fn a_folder_is_claimed_once_until_it_is_released() {
        let dir = tempfile::TempDir::new().unwrap();
        let paths = paths_in(dir.path());
        let first = DataFolder::claim(&paths).unwrap();
        assert!(matches!(DataFolder::claim(&paths), Err(ClaimError::Held)));
        drop(first);
        DataFolder::claim(&paths).expect("a released folder can be claimed again");
    }

    #[test]
    fn a_folder_goes_over_from_a_process_that_is_ending() {
        let dir = tempfile::TempDir::new().unwrap();
        let paths = paths_in(dir.path());
        let ending = DataFolder::claim(&paths).unwrap();
        let end = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            drop(ending);
        });
        DataFolder::claim(&paths).expect("the folder is waited for");
        end.join().unwrap();
    }

    #[test]
    fn a_folder_knows_what_is_in_it_whatever_the_way_there() {
        let dir = tempfile::TempDir::new().unwrap();
        let folder = DataFolder::claim(&paths_in(dir.path())).unwrap();
        std::fs::create_dir(folder.data().join("inner")).unwrap();
        let inside = [
            folder.data().join("identities.vault"),
            folder.data().join("inner/new"),
            folder.cache().join("new"),
            dir.path().join("cache/../data/new"),
        ];
        for path in inside {
            assert!(folder.holds(&path), "{}", path.display());
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(folder.data(), dir.path().join("link")).unwrap();
            assert!(folder.holds(&dir.path().join("link/new")));
        }
        for path in ["new", "data", "missing/new"] {
            assert!(!folder.holds(&dir.path().join(path)), "{path}");
        }
    }

    #[test]
    fn a_lock_file_left_by_an_earlier_run_does_not_claim_the_folder() {
        let dir = tempfile::TempDir::new().unwrap();
        let paths = paths_in(dir.path());
        paths.create().unwrap();
        std::fs::write(paths.data().join(LOCK_FILE), b"").unwrap();
        DataFolder::claim(&paths).expect("only a live process holds the folder");
    }

    #[test]
    fn a_folder_that_cannot_be_made_is_an_io_error_not_a_held_one() {
        let dir = tempfile::TempDir::new().unwrap();
        std::fs::write(dir.path().join("data"), b"a file in the way").unwrap();
        assert!(matches!(
            DataFolder::claim(&paths_in(dir.path())),
            Err(ClaimError::Io(_))
        ));
    }
}
