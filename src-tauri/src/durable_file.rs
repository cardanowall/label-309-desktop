//! Replacing a small file as a whole.
//!
//! The vault and the settings are each rewritten in full on every change. [`replace`] is
//! the one way to do it, and [`create`] where there must be no file yet: after a crash or
//! a power cut the file holds either the old content or the new, never a part of one.

use std::fs::File;
use std::io::{self, Write};
use std::path::Path;
use std::time::{Duration, Instant};

use tempfile::{NamedTempFile, PathPersistError, PersistError, TempPath};

/// The ending of a file that is still being written. [`remove_unfinished`]
/// recognises leftovers of an interrupted write by it.
const UNFINISHED_SUFFIX: &str = ".unfinished";

/// How long a file that somebody else has open is waited for.
const HELD_AT_MOST: Duration = Duration::from_secs(2);

/// Replace the file at `path` with `bytes`, creating it if it does not exist. Says
/// whether the new content is sure to be there after a power cut: before that, the old
/// file may come back.
///
/// The bytes go to a new file of their own in the same folder, with a random
/// name and owner-only access, reach the disk, and only then take the place of
/// the old file. Two writers never share that file, so they cannot mix their
/// bytes; the later one wins.
///
/// # Errors
///
/// Returns an I/O error if any step fails. The file at `path` is then as it was,
/// and the unfinished file is removed.
pub fn replace(path: &Path, bytes: &[u8]) -> io::Result<bool> {
    replace_by(path, |unfinished| fill(unfinished, bytes))
}

/// Like [`replace`], for a file that holds nothing secret and is the user's to pass on:
/// who else can read it is up to the system, as with any new file. With `replaces` it takes
/// the place of a file that is there, and otherwise only a free one, as [`create`] does.
///
/// Another name of a file that was at `path` still leads to the old content.
///
/// # Errors
///
/// As [`replace`] or [`create`].
pub fn put_open_to_all(path: &Path, bytes: &[u8], replaces: bool) -> io::Result<bool> {
    let mut builder = tempfile::Builder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        builder.permissions(std::fs::Permissions::from_mode(0o666));
    }
    put(
        path,
        &mut builder,
        |unfinished| fill(unfinished, bytes),
        |whole| match replaces {
            true => name_over(whole, path),
            false => name_anew(whole, path),
        },
    )
}

/// Like [`replace`], but only where there is no file yet.
///
/// # Errors
///
/// [`io::ErrorKind::AlreadyExists`] if there is one, however late it came, and the
/// errors of [`replace`]. Nothing at `path` is touched then.
pub fn create(path: &Path, bytes: &[u8]) -> io::Result<bool> {
    put(
        path,
        &mut tempfile::Builder::new(),
        |unfinished| fill(unfinished, bytes),
        |whole| name_anew(whole, path),
    )
}

/// Give a finished file the name `path`, in the place of a file that is there.
fn name_over(whole: NamedTempFile, path: &Path) -> Result<File, PersistError> {
    while_held(whole, |whole| {
        let named = whole.persist(path);
        named.map_err(|PersistError { error, file }| (error, file))
    })
    .map_err(|(error, file)| PersistError { error, file })
}

/// Give a finished file the name `path`, which is free.
fn name_anew(whole: NamedTempFile, path: &Path) -> Result<File, PersistError> {
    let named = while_held(whole, |whole| {
        let named = whole.persist_noclobber(path);
        named.map_err(|PersistError { error, file }| (error, file))
    })
    .map_err(|(error, file)| PersistError { error, file });
    let err = match named {
        Err(err) if has_no_such_step(&err.error, path) => err,
        named => return named,
    };
    match TakenName::take(path) {
        Ok(taken) => taken.give_to(|| name_over(err.file, path)),
        Err(error) => Err(PersistError {
            error,
            file: err.file,
        }),
    }
}

/// Rename the file at `from` to `to`, which is free.
///
/// # Errors
///
/// [`io::ErrorKind::AlreadyExists`] if there is a file by now, or another I/O error. Both
/// files are then as they were.
pub fn rename_anew(from: &Path, to: &Path) -> io::Result<()> {
    let named = while_held(TempPath::try_from_path(from)?, |whole| {
        let named = whole.persist_noclobber(to);
        named.map_err(|PathPersistError { error, path }| (error, path))
    });
    let Err((error, whole)) = named else {
        return Ok(());
    };
    whole.keep().map_err(|err| err.error)?;
    if !has_no_such_step(&error, to) {
        return Err(error);
    }
    TakenName::take(to)?.give_to(|| {
        while_held((), |()| std::fs::rename(from, to).map_err(|err| (err, ())))
            .map_err(|(error, ())| error)
    })
}

/// Rename `whole` with `rename`, which gives it back with its error, and do so again for as
/// long as somebody has one of the two files open, but not for ever.
///
/// Windows renames no file that is open, and none over one that is. Another writer has the file
/// open for a moment, and so has a virus scanner that looks at whatever is new.
fn while_held<W, T>(
    mut whole: W,
    rename: impl Fn(W) -> Result<T, (io::Error, W)>,
) -> Result<T, (io::Error, W)> {
    let give_up_at = Instant::now() + HELD_AT_MOST;
    loop {
        match rename(whole) {
            Err((error, back)) if is_held(&error) && Instant::now() < give_up_at => whole = back,
            renamed => return renamed,
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Whether a file was perhaps not renamed only because it is open. Windows says the same of a
/// file that may never be replaced.
fn is_held(error: &io::Error) -> bool {
    const ACCESS_DENIED: i32 = 5;
    const SHARING_VIOLATION: i32 = 32;
    cfg!(windows)
        && matches!(
            error.raw_os_error(),
            Some(ACCESS_DENIED | SHARING_VIOLATION)
        )
}

/// A name that was free and is taken by an empty file now, so that nobody else takes it
/// before the finished file is renamed over that one.
struct TakenName<'a>(&'a Path);

impl<'a> TakenName<'a> {
    fn take(path: &'a Path) -> io::Result<Self> {
        let mut options = File::options();
        options.write(true).create_new(true).open(path)?;
        Ok(Self(path))
    }

    /// Have `rename` put a file there. If it does not, the name is free again.
    fn give_to<T, E>(self, rename: impl FnOnce() -> Result<T, E>) -> Result<T, E> {
        rename().inspect_err(|_| {
            // Whoever has written into it meanwhile took it for a file of theirs.
            let is_empty = std::fs::symlink_metadata(self.0).is_ok_and(|there| there.len() == 0);
            if is_empty {
                let _ = std::fs::remove_file(self.0);
            }
        })
    }
}

/// Whether a file was not named `path` only because the file system cannot see that a name is
/// free and rename a file to it in one step, as those of many removable disks cannot. The
/// name is then taken first.
fn has_no_such_step(error: &io::Error, path: &Path) -> bool {
    let is_free =
        || std::fs::symlink_metadata(path).is_err_and(|err| err.kind() == io::ErrorKind::NotFound);
    error.kind() != io::ErrorKind::AlreadyExists && is_free()
}

fn fill(unfinished: &Path, bytes: &[u8]) -> io::Result<()> {
    std::fs::File::options()
        .write(true)
        .open(unfinished)?
        .write_all(bytes)
}

/// Like [`replace`], with `write` putting the content into the empty file at the
/// path it is given.
///
/// # Errors
///
/// Returns the error of `write` or an I/O error of any other step, with the file
/// at `path` as it was.
pub fn replace_by<E: From<io::Error>>(
    path: &Path,
    write: impl FnOnce(&Path) -> Result<(), E>,
) -> Result<bool, E> {
    put(path, &mut tempfile::Builder::new(), write, |whole| {
        name_over(whole, path)
    })
}

fn put<E: From<io::Error>>(
    path: &Path,
    builder: &mut tempfile::Builder<'_, '_>,
    write: impl FnOnce(&Path) -> Result<(), E>,
    name: impl FnOnce(NamedTempFile) -> Result<File, PersistError>,
) -> Result<bool, E> {
    let dir = path
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "a file needs a folder"))?;
    let unfinished = builder
        .prefix(".")
        .suffix(UNFINISHED_SUFFIX)
        .tempfile_in(dir)?;
    write(unfinished.path())?;
    unfinished.as_file().sync_all()?;
    let put = name(unfinished).map_err(|err| err.error)?;
    // The new content is in place, so nothing from here on is a failure to put it
    // there. On Windows, syncing the file after the rename is what writes the rename
    // out.
    let file = put.sync_all().is_ok();
    Ok(sync_dir(dir) && file)
}

/// Make a file that is in its place reach the disk. Says whether it is sure to be there
/// after a power cut.
pub fn settle(path: &Path) -> bool {
    // Windows writes out only a file that is open for writing.
    let file = File::options().write(true).open(path);
    let file = file.and_then(|file| file.sync_all());
    file.is_ok() && path.parent().is_some_and(sync_dir)
}

/// Make the entries of `dir`, new, renamed, and removed, reach the disk. Says whether
/// that is done as far as the system does it: Windows and some file systems do not offer
/// it for a folder, and nothing more can be done there.
pub fn sync_dir(dir: &Path) -> bool {
    if cfg!(windows) {
        return true;
    }
    match File::open(dir).and_then(|dir| dir.sync_all()) {
        Ok(()) => true,
        Err(err) => matches!(
            err.kind(),
            io::ErrorKind::Unsupported | io::ErrorKind::InvalidInput
        ),
    }
}

/// Remove what an interrupted [`replace`] left in `dir`. Only for a folder no
/// other process writes to, before anything in this one does.
///
/// # Errors
///
/// Returns an I/O error only if the folder cannot be read.
pub fn remove_unfinished(dir: &Path) -> io::Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with('.') && name.ends_with(UNFINISHED_SUFFIX) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names_in(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn replace_leaves_only_the_new_content() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("vault");
        for content in ["old", "new"] {
            let kept = replace(&path, content.as_bytes()).unwrap();
            assert!(kept, "the disk of the tests can be told to keep a file");
        }
        assert_eq!(std::fs::read(&path).unwrap(), b"new");
        assert_eq!(names_in(dir.path()), ["vault"]);
    }

    #[test]
    fn a_file_with_two_names_is_replaced_under_one_only() {
        let dir = tempfile::TempDir::new().unwrap();
        let (path, other) = (dir.path().join("list.cbor"), dir.path().join("vault"));
        std::fs::write(&other, b"the vault").unwrap();
        std::fs::hard_link(&other, &path).unwrap();
        assert!(put_open_to_all(&path, b"new", true).unwrap());
        assert_eq!(std::fs::read(&path).unwrap(), b"new");
        assert_eq!(std::fs::read(&other).unwrap(), b"the vault");
        assert_eq!(names_in(dir.path()), ["list.cbor", "vault"]);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let usual = dir.path().join("usual");
            std::fs::write(&usual, b"").unwrap();
            let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode();
            assert_eq!(mode(&path), mode(&usual));
        }
    }

    #[test]
    fn what_is_there_is_not_created_again() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("vault");
        assert!(create(&path, b"first").unwrap());
        let refused = create(&path, b"second").unwrap_err();
        assert_eq!(refused.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read(&path).unwrap(), b"first");
        assert_eq!(names_in(dir.path()), ["vault"]);
    }

    #[test]
    fn a_name_is_taken_only_while_it_is_free_and_not_for_nothing() {
        let dir = tempfile::TempDir::new().unwrap();
        let (path, whole) = (dir.path().join("vault"), dir.path().join("whole"));
        std::fs::write(&whole, b"whole").unwrap();
        let failed = TakenName::take(&path)
            .unwrap()
            .give_to(|| std::fs::rename(dir.path().join("nothing"), &path));
        assert!(failed.is_err());
        assert_eq!(names_in(dir.path()), ["whole"]);

        let taken = TakenName::take(&path).unwrap();
        assert!(TakenName::take(&path).is_err());
        taken.give_to(|| std::fs::rename(&whole, &path)).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"whole");
        assert!(TakenName::take(&path).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"whole");
        assert_eq!(names_in(dir.path()), ["vault"]);
    }

    /// A folder that cannot be opened cannot be told to reach the disk either.
    #[cfg(unix)]
    #[test]
    fn a_file_whose_folder_did_not_reach_the_disk_is_not_said_to_last() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("vault");
        let allow = |mode| {
            std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(mode)).unwrap();
        };
        allow(0o300);
        let (replaced, settled) = (replace(&path, b"new"), settle(&path));
        allow(0o700);
        assert!(!replaced.unwrap() && !settled);
        assert_eq!(std::fs::read(&path).unwrap(), b"new");
        assert!(settle(&path));
    }

    #[test]
    fn a_failed_replace_keeps_the_old_file_and_leaves_nothing_behind() {
        let dir = tempfile::TempDir::new().unwrap();
        // A folder with something in it cannot be replaced by a file.
        let path = dir.path().join("taken");
        std::fs::create_dir(&path).unwrap();
        std::fs::write(path.join("inside"), b"kept").unwrap();
        assert!(replace(&path, b"new").is_err());
        assert_eq!(std::fs::read(path.join("inside")).unwrap(), b"kept");
        assert_eq!(names_in(dir.path()), ["taken"]);
    }

    #[test]
    fn writers_racing_over_one_file_never_mix_their_bytes() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("vault");
        std::thread::scope(|scope| {
            for writer in 0..4u8 {
                let path = &path;
                scope.spawn(move || {
                    for _ in 0..20 {
                        replace(path, &vec![writer; 10_000]).unwrap();
                    }
                });
            }
        });
        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(bytes.len(), 10_000);
        assert!(bytes.iter().all(|b| *b == bytes[0]));
    }

    #[cfg(unix)]
    #[test]
    fn the_replaced_file_is_readable_by_its_owner_alone() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("vault");
        std::fs::write(&path, b"old").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        replace(&path, b"new").unwrap();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }

    #[test]
    fn only_unfinished_files_are_removed() {
        let dir = tempfile::TempDir::new().unwrap();
        for name in [".a1b2c3.unfinished", "vault", ".hidden", "note.unfinished"] {
            std::fs::write(dir.path().join(name), b"x").unwrap();
        }
        remove_unfinished(dir.path()).unwrap();
        assert_eq!(
            names_in(dir.path()),
            [".hidden", "note.unfinished", "vault"]
        );
    }
}
