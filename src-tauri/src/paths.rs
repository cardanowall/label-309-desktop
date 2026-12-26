//! The two folders the app keeps its files in.
//!
//! `data` holds what cannot be fetched again: the vault, the database, the
//! settings, and the sealed bytes of a publish that has not finished. `cache`
//! holds what can: ciphertext downloaded from public storage and files that live
//! only while something is being opened. The split is what lets the operating
//! system treat them differently: backups skip the cache folder, and a full disk
//! may be relieved from it.
//!
//! Neither folder roams. A Windows profile that follows the user between
//! machines would carry a vault and a live database along with it, and two
//! machines would then write the same files.

use std::io;
use std::path::{Path, PathBuf};

use tauri::{Manager, Runtime};

/// Where the app keeps its files.
#[derive(Debug, Clone)]
pub struct AppPaths {
    data: PathBuf,
    cache: PathBuf,
}

impl AppPaths {
    /// Keep the app's files in the two given folders.
    #[must_use]
    pub fn new(data: PathBuf, cache: PathBuf) -> Self {
        Self { data, cache }
    }

    /// The folders the operating system assigns to this app.
    ///
    /// # Errors
    ///
    /// Returns the resolver's error when the platform names no home folder.
    pub fn of_app<R: Runtime>(app: &impl Manager<R>) -> tauri::Result<Self> {
        let resolver = app.path();
        Ok(Self::new(
            resolver.app_local_data_dir()?,
            resolver.app_cache_dir()?,
        ))
    }

    /// The folder for what cannot be fetched again.
    #[must_use]
    pub fn data(&self) -> &Path {
        &self.data
    }

    /// The folder for what can.
    #[must_use]
    pub fn cache(&self) -> &Path {
        &self.cache
    }

    /// Create both folders if they do not exist, and close them to everybody but the
    /// owner. What the app keeps in them is then closed too, whatever its own mode is.
    ///
    /// # Errors
    ///
    /// Returns the I/O error of the folder that could not be created.
    pub fn create(&self) -> io::Result<()> {
        create_private_dir(&self.data)?;
        create_private_dir(&self.cache)
    }
}

/// Create a folder and its missing parents, with owner-only access on Unix, also if
/// the folder was there already. A Windows profile folder already carries an owner-only
/// access list, which new folders inherit.
fn create_private_dir(dir: &Path) -> io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn create_makes_both_folders_and_accepts_existing_ones() {
        let root = tempfile::TempDir::new().unwrap();
        let paths = AppPaths::new(root.path().join("a/data"), root.path().join("b/cache"));
        paths.create().unwrap();
        paths.create().unwrap();
        assert!(paths.data().is_dir());
        assert!(paths.cache().is_dir());
    }

    #[cfg(unix)]
    #[test]
    fn both_folders_are_closed_to_other_users_also_if_they_were_open() {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::TempDir::new().unwrap();
        let paths = AppPaths::new(root.path().join("data"), root.path().join("cache"));
        std::fs::create_dir(paths.data()).unwrap();
        std::fs::set_permissions(paths.data(), PermissionsExt::from_mode(0o755)).unwrap();
        paths.create().unwrap();
        for dir in [paths.data(), paths.cache()] {
            let mode = std::fs::metadata(dir).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o700, "{} is open to others", dir.display());
        }
    }
}
