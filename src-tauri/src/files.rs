//! The files the user chose, and how they are read.
//!
//! The window does not tell the core which file to read. The user chooses one, in the
//! dialog of the system or by dropping it on the window, and the core gives the window a
//! number for it. Whatever runs in the window can therefore have no other file hashed,
//! let alone published.
//!
//! What the core found when it read a file for the window stays with the number, for that
//! is the content the user has seen the hashes of. It is what is priced and published
//! then, whatever is at the same place by that time.

use std::fs::File;
use std::io::{self, Read, Seek as _};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, SystemTime};

use cardanowall::hash::dual_hash_stream;
use serde::{Deserialize, Serialize};
use specta::Type;

/// How much of a file is in memory while it is hashed.
const CHUNK_BYTES: usize = 64 * 1024;

/// The number the core gave a file the user chose. It is good until the app is closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(transparent)]
pub struct FileId(u32);

/// A file the user chose, as the window knows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ChosenFileDto {
    pub id: FileId,
    /// What it is called, without its folder.
    pub name: String,
    /// The folder it is in, to tell apart files of one name.
    pub folder: String,
}

/// A file the user chose.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChosenFile {
    pub path: PathBuf,
    /// What was in it when it was last read for the user. None while it is being read, and
    /// when it could not be.
    pub content: Option<FileHashes>,
    /// How often it was begun to be read.
    readings: u32,
}

/// A file that is being read for the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reading {
    pub path: PathBuf,
    id: FileId,
    number: u32,
}

/// The files the user chose since the app was started.
#[derive(Default)]
pub struct ChosenFiles(Mutex<Vec<ChosenFile>>);

impl ChosenFiles {
    /// Take on a file the user chose. A file has one number, however often it is chosen.
    /// `None` for one whose name is not Unicode: the app could not write it down.
    #[must_use]
    pub fn admit(&self, path: &Path) -> Option<ChosenFileDto> {
        let name = path.file_name()?.to_str()?.to_string();
        let folder = path.parent()?.to_str()?.to_string();
        let mut files = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let index = files
            .iter()
            .position(|known| known.path == path)
            .unwrap_or_else(|| {
                files.push(ChosenFile {
                    path: path.to_path_buf(),
                    content: None,
                    readings: 0,
                });
                files.len() - 1
            });
        Some(ChosenFileDto {
            id: FileId(u32::try_from(index).ok()?),
            name,
            folder,
        })
    }

    /// The file of a number, if one was given out.
    #[must_use]
    pub fn get(&self, id: FileId) -> Option<ChosenFile> {
        let files = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        files.get(usize::try_from(id.0).ok()?).cloned()
    }

    /// Have the file of a number read for the user. What was known of its content is not
    /// from here on.
    #[must_use]
    pub fn read(&self, id: FileId) -> Option<Reading> {
        let mut files = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let file = files.get_mut(usize::try_from(id.0).ok()?)?;
        file.content = None;
        file.readings += 1;
        Some(Reading {
            path: file.path.clone(),
            id,
            number: file.readings,
        })
    }

    /// What a file was found to have in it, or `None` if it could not be read. The user is
    /// shown the last of several readings, so only that one counts.
    pub fn was_read(&self, reading: &Reading, content: Option<FileHashes>) {
        let mut files = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let file = usize::try_from(reading.id.0)
            .ok()
            .and_then(|index| files.get_mut(index));
        if let Some(file) = file.filter(|file| file.readings == reading.number) {
            file.content = content;
        }
    }
}

/// The two hashes a record names a content by, and how long it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileHashes {
    pub sha256: [u8; 32],
    pub blake2b256: [u8; 32],
    pub size: u64,
}

/// Why a file was not read to its end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotRead {
    /// It is not there, is not a file with content, or cannot be read.
    Unreadable,
    /// It was changed while it was read, so what was read may never have been in it.
    Changed,
    /// Whoever asked does not want it any more.
    Cancelled,
}

/// How coarse the time of the last change of a file can be: some removable disks count it in
/// steps of two seconds, and the clock of a file server need not be the one here. Of two
/// changes within that nobody sees the second.
const COARSEST_STEP: Duration = Duration::from_secs(3);

/// Hash a file. No more than one chunk of it is in memory. `goes_on` is told how much was
/// read, before every chunk, and says whether to go on. A file that was changed a moment ago
/// is read twice, for its time does not tell whether it is being changed now.
///
/// # Errors
///
/// Returns [`NotRead`]; there is never a hash of a part, nor of parts of two versions.
pub fn hash(path: &Path, mut goes_on: impl FnMut(u64) -> bool) -> Result<FileHashes, NotRead> {
    let mut file = open_regular(path).map_err(|_| NotRead::Unreadable)?;
    let version = version_of(&file)?;
    // Before it is read, for that can take longer than the step: later its age tells nothing
    // of a change at the beginning.
    let is_new = is_new(version.1);
    let hashes = hash_content(&mut file, &mut goes_on)?;
    if is_new {
        file.rewind().map_err(|_| NotRead::Unreadable)?;
        if hash_content(&mut file, |_| goes_on(hashes.size))? != hashes {
            return Err(NotRead::Changed);
        }
    }
    if version_of(&file)? != version || hashes.size != version.0 {
        return Err(NotRead::Changed);
    }
    Ok(hashes)
}

/// Whether a file that was changed then may be changed again without its time telling so.
fn is_new(changed_at: Option<SystemTime>) -> bool {
    let age = changed_at.map(|then| SystemTime::now().duration_since(then));
    !matches!(age, Some(Ok(age)) if age > COARSEST_STEP)
}

/// Hash what is left to read of `file`, as [`hash`] does.
fn hash_content(
    file: &mut File,
    mut goes_on: impl FnMut(u64) -> bool,
) -> Result<FileHashes, NotRead> {
    let mut size = 0_u64;
    let mut failed = None;
    let hashes = dual_hash_stream(std::iter::from_fn(|| {
        if !goes_on(size) {
            failed = Some(NotRead::Cancelled);
            return None;
        }
        let mut chunk = vec![0; CHUNK_BYTES];
        loop {
            match file.read(&mut chunk) {
                Ok(0) => return None,
                Ok(read) => {
                    size += read as u64;
                    chunk.truncate(read);
                    return Some(chunk);
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => {
                    failed = Some(NotRead::Unreadable);
                    return None;
                }
            }
        }
    }));
    if let Some(failed) = failed {
        return Err(failed);
    }
    Ok(FileHashes {
        sha256: hashes.sha256,
        blake2b256: hashes.blake2b256,
        size,
    })
}

/// How long an open file is, and when it was last written to.
fn version_of(file: &File) -> Result<(u64, Option<SystemTime>), NotRead> {
    let metadata = file.metadata().map_err(|_| NotRead::Unreadable)?;
    Ok((metadata.len(), metadata.modified().ok()))
}

/// Open a file that has content of its own. A pipe or a device is refused: reading one
/// may never end, and even opening a pipe waits for somebody to write to it, unless
/// asked not to. So is a path that does not begin at the root: it is the name of a file that
/// the user chose on another device, and where they have it on this one nobody has said.
///
/// # Errors
///
/// Returns the error of opening it.
pub fn open_regular(path: &Path) -> io::Result<File> {
    if !path.is_absolute() {
        return Err(io::ErrorKind::NotFound.into());
    }
    let mut options = File::options();
    options.read(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::custom_flags(&mut options, libc::O_NONBLOCK);
    let file = options.open(path)?;
    if file.metadata()?.is_file() {
        Ok(file)
    } else {
        Err(io::ErrorKind::InvalidInput.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};
    use tempfile::TempDir;

    #[test]
    fn a_number_stands_for_the_file_that_was_chosen_and_for_no_other() {
        let files = ChosenFiles::default();
        let first = files.admit(Path::new("/a/one.pdf")).unwrap();
        let second = files.admit(Path::new("/b/one.pdf")).unwrap();
        assert_ne!(first.id, second.id);
        assert_eq!(files.admit(Path::new("/a/one.pdf")).unwrap(), first);
        assert_eq!(
            (first.name.as_str(), first.folder.as_str()),
            ("one.pdf", "/a")
        );
        assert_eq!(files.get(second.id).unwrap().path, Path::new("/b/one.pdf"));
        assert_eq!(files.get(FileId(2)), None);
    }

    #[test]
    fn a_file_that_is_written_to_while_it_is_read_has_no_hash() {
        use std::io::Write as _;
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("a");
        // It is replaced from the beginning, or it grows, once the first chunk was read.
        for appends in [false, true] {
            std::fs::write(&path, vec![7; CHUNK_BYTES * 2]).unwrap();
            let long_ago = SystemTime::now() - std::time::Duration::from_secs(60);
            let written = File::options().write(true).open(&path).unwrap();
            written.set_modified(long_ago).unwrap();
            let read = hash(&path, |done| {
                if done == CHUNK_BYTES as u64 {
                    let mut options = File::options();
                    let mut file = options.write(true).append(appends).open(&path).unwrap();
                    file.write_all(&[8; 10]).unwrap();
                }
                true
            });
            assert_eq!(read, Err(NotRead::Changed));
            assert!(hash(&path, |_| true).is_ok());
        }
    }

    /// The time of the change is the same as before it, as on a disk that counts in seconds.
    #[test]
    fn a_change_that_the_time_of_a_new_file_does_not_tell_is_seen() {
        use std::io::Write as _;
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("a");
        std::fs::write(&path, vec![7; CHUNK_BYTES * 2]).unwrap();
        let written_at = std::fs::metadata(&path).unwrap().modified().unwrap();
        let mut is_first = true;
        let read = hash(&path, |done| {
            if done == CHUNK_BYTES as u64 && std::mem::take(&mut is_first) {
                let mut file = File::options().write(true).open(&path).unwrap();
                file.write_all(&[8; 10]).unwrap();
                file.set_modified(written_at).unwrap();
            }
            true
        });
        assert_eq!(read, Err(NotRead::Changed));
    }

    /// It was new when it was opened, and is not by the time it is read to the end.
    #[test]
    fn a_change_that_the_time_does_not_tell_is_seen_however_long_the_file_is_read() {
        use std::io::Write as _;
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("a");
        let changed_at = SystemTime::now() - COARSEST_STEP + Duration::from_secs(1);
        let write = |bytes: &[u8]| {
            let mut file = File::options().write(true).open(&path).unwrap();
            file.write_all(bytes).unwrap();
            file.set_modified(changed_at).unwrap();
        };
        std::fs::write(&path, []).unwrap();
        write(&vec![7; CHUNK_BYTES * 2]);
        let mut is_first = true;
        let read = hash(&path, |done| {
            if done == CHUNK_BYTES as u64 && std::mem::take(&mut is_first) {
                write(&[8; 10]);
                std::thread::sleep(Duration::from_millis(1_100));
            }
            true
        });
        assert_eq!(read, Err(NotRead::Changed));
    }

    #[test]
    fn a_file_is_hashed_whole_and_its_reading_is_told() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("a");
        let content = vec![7; CHUNK_BYTES * 2 + 1];
        std::fs::write(&path, &content).unwrap();
        let mut told = Vec::new();
        let hashes = hash(&path, |done| {
            told.push(done);
            true
        })
        .unwrap();
        assert_eq!(hashes.sha256, <[u8; 32]>::from(Sha256::digest(&content)));
        assert_eq!(hashes.size, content.len() as u64);
        assert_eq!(told.first(), Some(&0));
        assert_eq!(told.last(), Some(&hashes.size));
    }

    #[test]
    fn the_content_of_a_file_is_that_of_its_last_reading() {
        let files = ChosenFiles::default();
        let id = files.admit(Path::new("/a/one.pdf")).unwrap().id;
        let content = |size| {
            Some(FileHashes {
                sha256: [1; 32],
                blake2b256: [2; 32],
                size,
            })
        };
        let known = || files.get(id).unwrap().content;
        let first = files.read(id).unwrap();
        files.was_read(&first, content(1));
        assert_eq!(known(), content(1));
        let second = files.read(id).unwrap();
        assert_eq!(known(), None);
        let third = files.read(id).unwrap();
        files.was_read(&third, content(3));
        files.was_read(&second, content(2));
        assert_eq!(known(), content(3));
    }

    #[test]
    fn there_is_no_hash_of_a_part_of_a_file() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("a");
        std::fs::write(&path, vec![7; CHUNK_BYTES * 2]).unwrap();
        assert_eq!(hash(&path, |done| done == 0), Err(NotRead::Cancelled));
        assert_eq!(hash(dir.path(), |_| true), Err(NotRead::Unreadable));
        assert_eq!(
            hash(&dir.path().join("none"), |_| true),
            Err(NotRead::Unreadable)
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_pipe_is_refused_at_once() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("pipe");
        let made = std::process::Command::new("mkfifo").arg(&path).status();
        assert!(made.unwrap().success());
        assert!(open_regular(&path).is_err());
    }
}
