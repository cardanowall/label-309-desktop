//! Writing the files that the user wants of the app, where they said in the save dialog.
//!
//! All of them are written here, so that the app does not go away in the middle of one: it
//! waits for them when it is closed, and is not replaced by a newer version meanwhile.
//!
//! What only the user may read, a seed or a decrypted file, goes to a hidden file beside the
//! destination first, and takes the destination's name only when it is complete and the
//! vault is still in the state it was opened under. That hidden file is plaintext in a
//! folder of the user's, so it must not survive a save that did not finish, however it
//! ended:
//!
//! - a failure or a lock removes it on the spot;
//! - [`Saves::finish_within`] gives the saves still running at exit the time to notice and
//!   do the same;
//! - a crash or a power cut leaves it behind, so every save first notes the file's path in
//!   the data folder, and [`Saves::remove_abandoned`] removes what those notes name at the
//!   next start.

use std::ffi::OsString;
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use crate::durable_file;

/// The sub-directory of the data folder that holds one note per running save.
const NOTES_DIR: &str = "unfinished-saves";

/// Why a save wrote nothing.
#[derive(Debug)]
pub enum SaveError {
    /// The content may no longer be written: the vault locked after it was
    /// opened.
    Revoked,
    /// The app is being closed or replaced, and no save begins any more.
    Closed,
    /// The file could not be written.
    Io(io::Error),
}

impl From<io::Error> for SaveError {
    fn from(err: io::Error) -> Self {
        Self::Io(err)
    }
}

/// Where the user wants a file, and what they answered when there was one already.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Destination {
    path: PathBuf,
    /// Whether it takes the place of a file. The dialog has asked about that one, and about
    /// none that comes there while the content is written.
    replaces: bool,
}

impl Destination {
    /// The place `path`, just chosen in the save dialog.
    #[must_use]
    pub fn chosen(path: PathBuf) -> Self {
        let replaces = std::fs::symlink_metadata(&path).is_ok();
        Self { path, replaces }
    }

    /// The name of the file, without where it is.
    #[must_use]
    pub fn name(&self) -> String {
        let name = self.path.file_name().unwrap_or_default();
        name.to_string_lossy().into_owned()
    }
}

/// The files that are being written for the user, and those that were interrupted.
#[derive(Debug, Clone)]
pub struct Saves {
    notes: PathBuf,
    running: Arc<Running>,
}

/// How many saves are writing now, and the signal that one ended.
#[derive(Debug, Default)]
struct Running {
    now: Mutex<Now>,
    ended: Condvar,
}

#[derive(Debug, Default)]
struct Now {
    count: usize,
    door: Door,
}

/// Whether a save may begin.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum Door {
    #[default]
    Open,
    /// Not until whoever closed it opens it again.
    Held,
    /// Not any more: the app is being closed.
    Closed,
}

impl Saves {
    /// Keep the notes of running saves in `data_dir`.
    ///
    /// # Errors
    ///
    /// Returns an I/O error if the notes folder cannot be created.
    pub fn new(data_dir: &Path) -> io::Result<Self> {
        let notes = data_dir.join(NOTES_DIR);
        std::fs::create_dir_all(&notes)?;
        Ok(Self {
            notes,
            running: Arc::default(),
        })
    }

    /// Write a file that only the user may read to `to` through `write_body`, or nothing at
    /// all.
    ///
    /// `allowed` is asked before the first byte and again right before the file
    /// takes its name; a body that writes for long asks it between its own steps
    /// and returns [`SaveError::Revoked`] once it says no.
    ///
    /// The hidden file has a random name, is created rather than opened, and on
    /// Unix refuses a symbolic link, so nothing placed in the destination folder
    /// beforehand can redirect the content.
    ///
    /// # Errors
    ///
    /// [`SaveError::Revoked`] when `allowed` said no, [`SaveError::Closed`] when no
    /// save begins any more, and [`SaveError::Io`] when a file could not be written, or
    /// another one came to a place that was free when it was chosen. The destination is then
    /// as it was. When the disk only does not confirm that the file is there to stay, it is
    /// an error too, for the user may rely on it.
    pub fn write(
        &self,
        to: &Destination,
        allowed: &dyn Fn() -> bool,
        write_body: impl FnOnce(&mut File) -> Result<(), SaveError>,
    ) -> Result<(), SaveError> {
        // Counted first and asked second, so that an exit that finds no save
        // running is not followed by one.
        let _running = self.begin_work()?;
        if !allowed() {
            return Err(SaveError::Revoked);
        }
        let unfinished = self.begin(&to.path)?;
        let mut file = unfinished.create()?;
        write_body(&mut file)?;
        file.sync_all()?;
        drop(file);
        if !allowed() {
            return Err(SaveError::Revoked);
        }
        if to.replaces {
            std::fs::rename(&unfinished.file, &to.path)?;
        } else {
            durable_file::rename_anew(&unfinished.file, &to.path)?;
        }
        see_that_it_stays(&to.path, durable_file::settle(&to.path))
    }

    /// Write a file that holds nothing secret to `to`: who else can read it is up to the
    /// system.
    ///
    /// # Errors
    ///
    /// As [`write`](Self::write), but for [`SaveError::Revoked`].
    pub fn write_open_to_all(&self, to: &Destination, bytes: &[u8]) -> Result<(), SaveError> {
        let _running = self.begin_work()?;
        let is_lasting = durable_file::put_open_to_all(&to.path, bytes, to.replaces)?;
        see_that_it_stays(&to.path, is_lasting)
    }

    /// Begin something else that is not to be interrupted, until the returned value is
    /// dropped.
    ///
    /// # Errors
    ///
    /// [`SaveError::Closed`] when nothing begins any more.
    pub fn begin_work(&self) -> Result<Work, SaveError> {
        let mut now = self.running.lock();
        if now.door != Door::Open {
            return Err(SaveError::Closed);
        }
        now.count += 1;
        Ok(Work(Arc::clone(&self.running)))
    }

    /// Whether a save may begin now.
    #[must_use]
    pub fn is_open(&self) -> bool {
        self.running.lock().door == Door::Open
    }

    /// Let no other save begin. Called at exit, before the vault is locked.
    pub fn refuse_new(&self) {
        self.running.lock().door = Door::Closed;
    }

    /// Let no other save begin until [`release`](Self::release), unless one is running or
    /// somebody has done this already. Returns whether it is so.
    #[must_use]
    pub fn hold(&self) -> bool {
        let mut now = self.running.lock();
        let may_hold = now.count == 0 && now.door == Door::Open;
        if may_hold {
            now.door = Door::Held;
        }
        may_hold
    }

    /// Let saves begin again. Only for whoever has [held](Self::hold) them.
    pub fn release(&self) {
        let mut now = self.running.lock();
        if now.door == Door::Held {
            now.door = Door::Open;
        }
    }

    /// Wait up to `limit` for the running saves to end. Called at exit after the
    /// vault was locked, which is what makes them stop.
    pub fn finish_within(&self, limit: Duration) {
        let now = self.running.lock();
        let _ = self
            .running
            .ended
            .wait_timeout_while(now, limit, |now| now.count > 0);
    }

    /// Remove the hidden files that saves of an earlier run left behind. Called
    /// at startup, before any save of this run.
    ///
    /// A note is kept while the folder it points into is missing or is another one, such as
    /// the empty one that a disk is attached to: the file may be on a disk that is not
    /// connected now.
    ///
    /// # Errors
    ///
    /// Returns an I/O error only if the notes folder cannot be read.
    pub fn remove_abandoned(&self) -> io::Result<()> {
        for entry in std::fs::read_dir(&self.notes)? {
            let note = entry?.path();
            let (file, folder) = match read_note(&note) {
                Ok(Some(named)) => named,
                Ok(None) => {
                    let _ = std::fs::remove_file(&note);
                    continue;
                }
                // It may name a file all the same; the next start asks again.
                Err(_) => continue,
            };
            if remove_hidden(&file, &folder) {
                let _ = std::fs::remove_file(&note);
            }
        }
        Ok(())
    }

    /// Leave what a save to `path` leaves when the process ends in the middle.
    #[cfg(test)]
    pub(crate) fn abandon_for_test(&self, path: &Path, written: &[u8]) {
        let unfinished = self.begin(path).unwrap();
        std::io::Write::write_all(&mut unfinished.create().unwrap(), written).unwrap();
        // Nothing cleans up.
        std::mem::forget(unfinished);
    }

    /// Note the hidden file of a save to `path`, before the file exists.
    fn begin(&self, path: &Path) -> io::Result<Unfinished> {
        let invalid = || io::Error::new(io::ErrorKind::InvalidInput, "not a file path");
        let folder = path.parent().ok_or_else(invalid)?;
        let name = path.file_name().ok_or_else(invalid)?;
        let token = uuid::Uuid::new_v4().simple().to_string();
        let mut hidden = OsString::from(".");
        hidden.push(name);
        hidden.push(hidden_suffix(&token));
        let file = std::path::absolute(folder)?.join(hidden);
        let note = self.notes.join(&token);
        let folder = FolderId::of_that_of(&file)?;
        let text = [&folder.0[..], &path_bytes::encode(&file)].concat();
        // A file that nothing is sure to lead to after a power cut would stay there.
        if !durable_file::replace(&note, &text)? {
            let _ = std::fs::remove_file(&note);
            return Err(not_confirmed());
        }
        Ok(Unfinished { file, folder, note })
    }
}

impl Running {
    fn lock(&self) -> std::sync::MutexGuard<'_, Now> {
        self.now.lock().expect("running-saves Mutex poisoned")
    }
}

fn not_confirmed() -> io::Error {
    io::Error::other("the disk did not confirm that the file is there to stay")
}

/// `is_lasting` is what the disk said of the file. Of one in a folder that the user may only
/// write to, such as one for others to drop files into, nobody can ask it.
fn see_that_it_stays(file: &Path, is_lasting: bool) -> Result<(), SaveError> {
    if is_lasting || !can_be_looked_into(file) {
        return Ok(());
    }
    Err(not_confirmed().into())
}

/// Whether the folder of `file` can be opened, which it takes to have it reach the disk.
fn can_be_looked_into(file: &Path) -> bool {
    let folder = file.parent().map(File::open);
    !matches!(folder, Some(Err(err)) if err.kind() == io::ErrorKind::PermissionDenied)
}

/// Something that is being written. The app is not replaced, nor closed right away, as long
/// as this is there.
#[derive(Debug)]
pub struct Work(Arc<Running>);

impl Drop for Work {
    fn drop(&mut self) {
        self.0.lock().count -= 1;
        self.0.ended.notify_all();
    }
}

/// Make a removal or a rename in the folder of `file` reach the disk. Says whether it is
/// there; see [`durable_file::sync_dir`].
fn sync_folder_of(file: &Path) -> bool {
    file.parent().is_some_and(durable_file::sync_dir) || !can_be_looked_into(file)
}

/// What tells a folder from another one that is at the same place at another time: the empty
/// one that a disk is attached to is not the one on the disk.
#[derive(PartialEq, Eq)]
struct FolderId([u8; 16]);

impl FolderId {
    fn of_that_of(file: &Path) -> io::Result<Self> {
        let folder = file.parent().unwrap_or(file).metadata()?;
        let made = folder.created().ok();
        let made = made.and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok());
        let made = made.map_or(0, |since| since.as_micros());
        #[cfg(unix)]
        let number = std::os::unix::fs::MetadataExt::ino(&folder);
        #[cfg(not(unix))]
        let number = 0u64;
        let id = (made << 64) | u128::from(number);
        Ok(Self(id.to_be_bytes()))
    }
}

/// Remove a hidden file from the folder it was begun in, and say whether it is gone for
/// good. While that folder is missing or another one is in its place, nobody can tell: the
/// disk with the file may only not be connected.
fn remove_hidden(file: &Path, folder: &FolderId) -> bool {
    let is_away = match std::fs::remove_file(file) {
        Ok(()) => true,
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            FolderId::of_that_of(file).is_ok_and(|now| now == *folder)
        }
        Err(_) => false,
    };
    is_away && sync_folder_of(file)
}

/// The hidden file of a save, the folder it is in, and the note that names both. Dropping it
/// removes the file and the note, in this order and with the first on the disk before the
/// second goes: a note without its file is harmless, a file without its note would stay.
/// After the file took its final name there is no file left to remove.
struct Unfinished {
    file: PathBuf,
    folder: FolderId,
    note: PathBuf,
}

impl Unfinished {
    fn create(&self) -> io::Result<File> {
        let mut options = File::options();
        // To be read as well: what is written may have to be checked before it is kept.
        options.read(true).write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
            options.custom_flags(libc::O_NOFOLLOW);
        }
        options.open(&self.file)
    }
}

impl Drop for Unfinished {
    fn drop(&mut self) {
        if remove_hidden(&self.file, &self.folder) {
            let _ = std::fs::remove_file(&self.note);
        }
    }
}

/// The ending that ties a hidden file to the note named `token`.
fn hidden_suffix(token: &str) -> String {
    format!(".{token}.tmp")
}

/// The hidden file a note names and the folder it was in, or `None` when the file is not a note of ours:
/// the path must end the way [`Saves::begin`] makes it end for this very
/// note, so nothing else on the disk can be removed through one.
///
/// # Errors
///
/// Returns an I/O error if the note could not be read, which says nothing about
/// whose it is.
fn read_note(note: &Path) -> io::Result<Option<(PathBuf, FolderId)>> {
    let bytes = std::fs::read(note)?;
    let named = || {
        let (folder, path) = bytes.split_first_chunk()?;
        let token = note.file_name()?.to_str()?;
        uuid::Uuid::try_parse(token).ok()?;
        let file = path_bytes::decode(path)?;
        let name = file.file_name()?.to_string_lossy();
        (file.is_absolute() && name.starts_with('.') && name.ends_with(&hidden_suffix(token)))
            .then_some((file, FolderId(*folder)))
    };
    Ok(named())
}

/// A path as bytes and back, exactly, for names that are not valid Unicode too.
mod path_bytes {
    use std::path::{Path, PathBuf};

    #[cfg(unix)]
    pub fn encode(path: &Path) -> Vec<u8> {
        use std::os::unix::ffi::OsStrExt;
        path.as_os_str().as_bytes().to_vec()
    }

    #[cfg(unix)]
    pub fn decode(bytes: &[u8]) -> Option<PathBuf> {
        use std::os::unix::ffi::OsStringExt;
        Some(std::ffi::OsString::from_vec(bytes.to_vec()).into())
    }

    #[cfg(windows)]
    pub fn encode(path: &Path) -> Vec<u8> {
        use std::os::windows::ffi::OsStrExt;
        path.as_os_str()
            .encode_wide()
            .flat_map(u16::to_le_bytes)
            .collect()
    }

    #[cfg(windows)]
    pub fn decode(bytes: &[u8]) -> Option<PathBuf> {
        use std::os::windows::ffi::OsStringExt;
        let (units, []) = bytes.as_chunks::<2>() else {
            return None;
        };
        let units: Vec<u16> = units.iter().map(|unit| u16::from_le_bytes(*unit)).collect();
        Some(std::ffi::OsString::from_wide(&units).into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use tempfile::TempDir;

    fn names_in(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    fn always() -> bool {
        true
    }

    fn to(path: &Path) -> Destination {
        Destination::chosen(path.to_path_buf())
    }

    /// A note of a save to `path`, wherever that is.
    fn note_of(path: &Path) -> Vec<u8> {
        [&[0; 16][..], &path_bytes::encode(path)].concat()
    }

    #[test]
    fn a_finished_save_leaves_the_file_and_nothing_else() {
        let (data, user) = (TempDir::new().unwrap(), TempDir::new().unwrap());
        let saves = Saves::new(data.path()).unwrap();
        let path = user.path().join("letter.pdf");
        std::fs::write(&path, b"previous").unwrap();
        saves
            .write(&to(&path), &always, |file| Ok(file.write_all(b"content")?))
            .unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"content");
        assert_eq!(names_in(user.path()), ["letter.pdf"]);
        assert!(names_in(&data.path().join(NOTES_DIR)).is_empty());
    }

    #[test]
    fn a_save_that_fails_or_is_revoked_leaves_the_folder_as_it_was() {
        let (data, user) = (TempDir::new().unwrap(), TempDir::new().unwrap());
        let saves = Saves::new(data.path()).unwrap();
        let path = user.path().join("letter.pdf");
        std::fs::write(&path, b"previous").unwrap();

        let failed = saves.write(&to(&path), &always, |file| {
            file.write_all(b"half")?;
            Err(io::Error::other("the disk went away").into())
        });
        assert!(matches!(failed, Err(SaveError::Io(_))));

        // The vault locks while the body is being written.
        let allowed = std::cell::Cell::new(true);
        let revoked = saves.write(&to(&path), &|| allowed.get(), |file| {
            file.write_all(b"whole")?;
            allowed.set(false);
            Ok(())
        });
        assert!(matches!(revoked, Err(SaveError::Revoked)));

        assert_eq!(std::fs::read(&path).unwrap(), b"previous");
        assert_eq!(names_in(user.path()), ["letter.pdf"]);
        assert!(names_in(&data.path().join(NOTES_DIR)).is_empty());
    }

    #[test]
    fn what_a_crash_leaves_is_removed_at_the_next_start() {
        let (data, user) = (TempDir::new().unwrap(), TempDir::new().unwrap());
        let path = user.path().join("letter.pdf");
        {
            let saves = Saves::new(data.path()).unwrap();
            saves.abandon_for_test(&path, b"secret");
        }
        std::fs::write(user.path().join("other.pdf"), b"mine").unwrap();
        assert_eq!(names_in(user.path()).len(), 2);

        let saves = Saves::new(data.path()).unwrap();
        saves.remove_abandoned().unwrap();
        assert_eq!(names_in(user.path()), ["other.pdf"]);
        assert!(names_in(&data.path().join(NOTES_DIR)).is_empty());
    }

    #[test]
    fn a_note_waits_for_a_folder_that_is_not_there_now() {
        let (data, disk) = (TempDir::new().unwrap(), TempDir::new().unwrap());
        let mounted = disk.path().join("stick");
        let away = disk.path().join("unplugged");
        std::fs::create_dir(&mounted).unwrap();
        let saves = Saves::new(data.path()).unwrap();
        saves.abandon_for_test(&mounted.join("letter.pdf"), b"secret");

        std::fs::rename(&mounted, &away).unwrap();
        saves.remove_abandoned().unwrap();
        std::fs::rename(&away, &mounted).unwrap();
        assert_eq!(names_in(&mounted).len(), 1);

        saves.remove_abandoned().unwrap();
        assert!(names_in(&mounted).is_empty());
        assert!(names_in(&data.path().join(NOTES_DIR)).is_empty());
    }

    /// Some systems leave the folder that a disk was attached to.
    #[test]
    fn a_note_waits_for_the_disk_that_an_empty_folder_stands_for() {
        let (data, disk) = (TempDir::new().unwrap(), TempDir::new().unwrap());
        let (mounted, away) = (disk.path().join("stick"), disk.path().join("unplugged"));
        std::fs::create_dir(&mounted).unwrap();
        let saves = Saves::new(data.path()).unwrap();
        saves.abandon_for_test(&mounted.join("letter.pdf"), b"secret");

        std::fs::rename(&mounted, &away).unwrap();
        std::fs::create_dir(&mounted).unwrap();
        saves.remove_abandoned().unwrap();
        std::fs::remove_dir(&mounted).unwrap();
        std::fs::rename(&away, &mounted).unwrap();
        saves.remove_abandoned().unwrap();
        assert!(names_in(&mounted).is_empty());
        assert!(names_in(&data.path().join(NOTES_DIR)).is_empty());
    }

    /// Windows lets no folder go in which a file is open, so there it cannot be played.
    #[cfg(unix)]
    #[test]
    fn a_save_whose_disk_went_away_is_cleaned_up_when_it_is_back() {
        let (data, disk) = (TempDir::new().unwrap(), TempDir::new().unwrap());
        let (mounted, away) = (disk.path().join("stick"), disk.path().join("unplugged"));
        std::fs::create_dir(&mounted).unwrap();
        let saves = Saves::new(data.path()).unwrap();
        let failed = saves.write(&to(&mounted.join("letter.pdf")), &always, |file| {
            file.write_all(b"secret")?;
            std::fs::rename(&mounted, &away)?;
            // As some systems leave it.
            std::fs::create_dir(&mounted)?;
            Err(io::Error::other("the disk went away").into())
        });
        assert!(failed.is_err());
        std::fs::remove_dir(&mounted).unwrap();
        std::fs::rename(&away, &mounted).unwrap();
        assert_eq!(names_in(&mounted).len(), 1);
        saves.remove_abandoned().unwrap();
        assert!(names_in(&mounted).is_empty());
        assert!(names_in(&data.path().join(NOTES_DIR)).is_empty());
    }

    #[test]
    fn a_note_of_a_file_that_is_gone_goes_too() {
        let (data, user) = (TempDir::new().unwrap(), TempDir::new().unwrap());
        let saves = Saves::new(data.path()).unwrap();
        saves.abandon_for_test(&user.path().join("letter.pdf"), b"secret");
        let left = user.path().join(&names_in(user.path())[0]);
        std::fs::remove_file(left).unwrap();
        saves.remove_abandoned().unwrap();
        assert!(names_in(&data.path().join(NOTES_DIR)).is_empty());
    }

    /// The dialog has asked about none.
    #[test]
    fn a_file_that_came_meanwhile_stays() {
        let (data, user) = (TempDir::new().unwrap(), TempDir::new().unwrap());
        let saves = Saves::new(data.path()).unwrap();
        let path = user.path().join("letter.pdf");
        let place = to(&path);
        let late = saves.write(&place, &always, |file| {
            std::fs::write(&path, b"of somebody else")?;
            Ok(file.write_all(b"content")?)
        });
        assert!(matches!(late, Err(SaveError::Io(_))));
        assert!(saves.write_open_to_all(&place, b"content").is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"of somebody else");
        assert_eq!(names_in(user.path()), ["letter.pdf"]);

        saves.write_open_to_all(&to(&path), b"content").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"content");
        let new = user.path().join("new.pdf");
        saves.write_open_to_all(&to(&new), b"public").unwrap();
        assert_eq!(std::fs::read(&new).unwrap(), b"public");
    }

    #[test]
    fn a_note_cannot_name_any_other_file() {
        let (data, user) = (TempDir::new().unwrap(), TempDir::new().unwrap());
        let saves = Saves::new(data.path()).unwrap();
        let notes = data.path().join(NOTES_DIR);
        let precious = user.path().join("thesis.odt");
        std::fs::write(&precious, b"years").unwrap();
        let token = uuid::Uuid::new_v4().simple().to_string();
        std::fs::write(notes.join(token), note_of(&precious)).unwrap();
        std::fs::write(notes.join("not-a-token"), note_of(&precious)).unwrap();

        saves.remove_abandoned().unwrap();
        assert_eq!(std::fs::read(&precious).unwrap(), b"years");
        assert!(names_in(&notes).is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn a_note_that_cannot_be_read_now_is_kept() {
        use std::os::unix::fs::PermissionsExt;
        let (data, user) = (TempDir::new().unwrap(), TempDir::new().unwrap());
        let saves = Saves::new(data.path()).unwrap();
        saves.abandon_for_test(&user.path().join("letter.pdf"), b"secret");
        let notes = data.path().join(NOTES_DIR);
        let note = notes.join(&names_in(&notes)[0]);
        let mode = |mode| std::fs::set_permissions(&note, std::fs::Permissions::from_mode(mode));

        mode(0o000).unwrap();
        saves.remove_abandoned().unwrap();
        assert!(note.exists());

        mode(0o600).unwrap();
        saves.remove_abandoned().unwrap();
        assert!(names_in(user.path()).is_empty());
        assert!(names_in(&notes).is_empty());
    }

    #[test]
    fn no_save_begins_after_the_exit() {
        let (data, user) = (TempDir::new().unwrap(), TempDir::new().unwrap());
        let saves = Saves::new(data.path()).unwrap();
        saves.refuse_new();
        let late = saves.write(&to(&user.path().join("letter.pdf")), &always, |_| Ok(()));
        assert!(matches!(late, Err(SaveError::Closed)));
        assert!(names_in(user.path()).is_empty());
    }

    #[test]
    fn exit_waits_for_a_running_save_to_clean_up() {
        let (data, user) = (TempDir::new().unwrap(), TempDir::new().unwrap());
        let saves = Saves::new(data.path()).unwrap();
        let path = user.path().join("film.mp4");
        let locked = std::sync::atomic::AtomicBool::new(false);
        let (started, wait_started) = std::sync::mpsc::channel();
        std::thread::scope(|scope| {
            let (saves, path, locked) = (&saves, &path, &locked);
            scope.spawn(move || {
                let allowed = || !locked.load(std::sync::atomic::Ordering::SeqCst);
                let result = saves.write(&to(path), &allowed, |file| {
                    file.write_all(b"the beginning")?;
                    started.send(()).unwrap();
                    while allowed() {
                        file.write_all(&[0u8; 4096])?;
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Err(SaveError::Revoked)
                });
                assert!(matches!(result, Err(SaveError::Revoked)));
            });
            wait_started.recv().unwrap();
            assert_eq!(names_in(user.path()).len(), 1);
            locked.store(true, std::sync::atomic::Ordering::SeqCst);
            saves.finish_within(Duration::from_secs(30));
            assert!(names_in(user.path()).is_empty());
        });
    }
}
