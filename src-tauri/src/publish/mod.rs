//! Publishing: from the files the user chose to records the gateway has accepted.
//!
//! What the user confirms with one press is a publication of one or more parts, and each
//! part is one record ([`plan`]). A [`Job`](run::Job) takes a part through these steps:
//!
//! 1. **read** its files, for their hashes;
//! 2. **seal** them, if only some may read them ([`seal`]);
//! 3. **store** them, which the gateway charges for ([`upload`]);
//! 4. **write** the record, signed if the user wants that ([`record`]);
//! 5. **send** it, which the gateway charges the rest for ([`send`]);
//! 6. put it into Sent.
//!
//! Every step is written down when it is done
//! ([`db::publications`](crate::db::publications)), and what is written decides what
//! comes next. So it does not matter whether a publication goes on after a lost
//! connection, a rejected key or the end of the app: nothing is paid for twice. What it
//! may cost is what the user agreed to ([`price`]).
//!
//! No secret is written down. The passphrase of a sealed record is asked for again if a
//! file is still to be sealed, and the key that signs stays where [`SigningProvider`] has
//! it.

use std::path::{Path, PathBuf};

use self::running::RunningPublishes;
pub use self::sound::is_sound;
use crate::ipc::error::IpcError;

pub mod control;
pub(crate) mod errors;
pub mod gate;
pub mod offers;
pub mod overview;
pub mod plan;
pub mod price;
pub mod progress;
pub mod quotes;
pub mod record;
pub mod run;
pub mod running;
mod seal;
mod send;
mod sound;
mod upload;
mod work;

#[cfg(test)]
mod stand_in_gateway;
#[cfg(test)]
mod tests;

/// Where every file is stored.
const STORAGE_TARGET: &str = "arweave";

/// The folder of the sealed copies, among the app's data.
pub const QUARANTINE_DIR: &str = "unfinished-publishes";

/// Where the sealed copy of a file is until it is stored.
///
/// It has to stay: sealed again, the file would have another ciphertext, and what was
/// uploaded or paid for of the first one would be lost.
#[derive(Clone, Debug)]
pub struct PublishQuarantine {
    root: PathBuf,
}

impl PublishQuarantine {
    /// The folder in `data_dir`, made if it is not there.
    ///
    /// # Errors
    ///
    /// Returns the error of making it.
    pub fn new(data_dir: &Path) -> std::io::Result<Self> {
        let root = data_dir.join(QUARANTINE_DIR);
        std::fs::create_dir_all(&root)?;
        Ok(Self { root })
    }

    /// The copy of a file of a part of a publication.
    #[must_use]
    pub fn path_for(&self, id: &str, position: u32, file: u32) -> PathBuf {
        self.root.join(format!("{id}.{position}.{file}.ct"))
    }

    /// Remove the copy of a file, if there is one.
    pub fn remove(&self, id: &str, position: u32, file: u32) {
        let _ = std::fs::remove_file(self.path_for(id, position, file));
    }

    /// Remove the copies that no publication needs. One is left when the app stops between
    /// the last write of a step and the removal, or when the system refuses the removal,
    /// and it can be gigabytes.
    ///
    /// The copies of a publication that is running are left alone. `needed` says which files
    /// of one are sealed and not stored, as `(part, file)`. It is asked, and the copy
    /// removed, while no job can begin: that would seal a file into the same place.
    pub fn remove_unused(
        &self,
        running: &RunningPublishes,
        needed: impl Fn(&str) -> rusqlite::Result<Vec<(u32, u32)>>,
    ) {
        for copy in std::fs::read_dir(&self.root)
            .into_iter()
            .flatten()
            .flatten()
        {
            let (path, name) = (copy.path(), copy.file_name());
            let name = name.to_string_lossy();
            let id = name.split('.').next().unwrap_or_default();
            running.unless_running(id, || {
                let is_needed = needed(id).map_or(true, |files| {
                    let mut files = files.iter();
                    files.any(|(position, file)| self.path_for(id, *position, *file) == path)
                });
                if !is_needed {
                    let _ = std::fs::remove_file(&path);
                }
            });
        }
    }
}

/// Whoever has the keys that sign records.
pub trait SigningProvider {
    /// See that the key of this public key is there. A record is signed after its files were
    /// stored and paid for, which is too late to find that out.
    ///
    /// # Errors
    ///
    /// As [`sign`](Self::sign).
    fn can_sign(&self, public_key: &[u8]) -> Result<(), IpcError>;

    /// Sign these bytes with the key of this public key, which itself stays where it is.
    ///
    /// # Errors
    ///
    /// Returns [`IpcError::locked`] when the vault is locked by now, and
    /// [`NoVault`](crate::ipc::error::IpcErrorCode::NoVault) when no identity in it has the
    /// key.
    fn sign(&self, public_key: &[u8], sig_structure_bytes: &[u8]) -> Result<Vec<u8>, IpcError>;
}
