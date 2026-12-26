//! Putting another database in the place of one that cannot be used.
//!
//! The old one is moved, with what only makes sense beside it, into a dated folder
//! of its own. Nothing of it is deleted. Then its copy takes its place, or nothing
//! does and a new one is made when the app opens.
//!
//! That takes several steps, and the app may end between any two of them. The end of
//! the folder's name says how far it has come, and every step can be asked for again.
//! So [`finish`], called before the database is opened, always knows what is left:
//!
//! 1. `.preparing`: what is to take the place is being made ready inside the folder.
//!    Nothing else was touched yet, so this is dropped, and the user is asked again.
//! 2. `.unfinished`: it is ready. The old files are being moved in.
//! 3. `.restoring`: they are all there. What was made ready is being moved out.
//! 4. No such end: done.

use std::io;
use std::path::{Path, PathBuf};

use crate::db;
use crate::durable_file;
use crate::publish::QUARANTINE_DIR;

/// What the folders of replaced databases are called, before the date.
const SET_ASIDE: &str = "database-set-aside-";
const PREPARING: &str = ".preparing";
const UNFINISHED: &str = ".unfinished";
const RESTORING: &str = ".restoring";
/// The folder for what takes the place, inside the other.
const NEXT: &str = "next";

/// What takes the place of the database.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Replacement {
    /// The copy the app keeps of it.
    Copy,
    /// A new one, made when the app opens the next time.
    New,
}

/// Set the database in `data` aside and put `replacement` in its place.
///
/// # Errors
///
/// Returns the error of the step that failed. If that was before the first file
/// moved, everything is as it was; after it, [`finish`] goes on from there.
pub fn replace_database(data: &Path, replacement: Replacement) -> io::Result<()> {
    let name = dated_name(data, SET_ASIDE);
    let folder = |end: &str| data.join(format!("{name}{end}"));
    let preparing = folder(PREPARING);
    let next = preparing.join(NEXT);
    step(|| std::fs::create_dir_all(&next))?;
    if replacement == Replacement::Copy {
        step(|| db::spare::restore_into(data, &next))?;
    }
    durable_file::sync_dir(&next);
    durable_file::sync_dir(&preparing);
    rename(&preparing, &folder(UNFINISHED))?;
    finish(data)
}

/// A name in `data` that nothing has yet: `prefix`, the time, and a number if there are
/// several of the same second.
pub fn dated_name(data: &Path, prefix: &str) -> String {
    let now = crate::vault::now_iso8601().replace(':', "-");
    (1..)
        .map(|n| match n {
            1 => format!("{prefix}{now}"),
            n => format!("{prefix}{now}-{n}"),
        })
        .find(|name| !data.join(name).exists())
        .expect("there is always a next number")
}

/// Finish what a [`replace_database`] that was cut short began, or drop it if it had
/// not touched anything yet.
///
/// # Errors
///
/// Returns the error of the step that failed.
pub fn finish(data: &Path) -> io::Result<()> {
    let entries: Vec<_> = std::fs::read_dir(data)?.collect::<io::Result<_>>()?;
    for entry in entries {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if !name.starts_with(SET_ASIDE) {
            continue;
        }
        let path = entry.path();
        if name.ends_with(PREPARING) {
            step(|| std::fs::remove_dir_all(&path))?;
        } else if name.ends_with(UNFINISHED) {
            move_in(data, &path)?;
        } else if name.ends_with(RESTORING) {
            move_out(data, &path)?;
        }
    }
    Ok(())
}

/// Move the old files into `folder`. The sealed files of unfinished publications are
/// among them: only the old database says what they are.
fn move_in(data: &Path, folder: &Path) -> io::Result<()> {
    let files = db::user_files();
    for name in files.iter().map(String::as_str).chain([QUARANTINE_DIR]) {
        match rename(&data.join(name), &folder.join(name)) {
            Err(err) if err.kind() != io::ErrorKind::NotFound => return Err(err),
            _ => {}
        }
    }
    durable_file::sync_dir(folder);
    durable_file::sync_dir(data);
    // Only the end of the name goes: the rest has no dot in it.
    let restoring = folder.with_extension(&RESTORING[1..]);
    rename(folder, &restoring)?;
    move_out(data, &restoring)
}

/// Move what was made ready in `folder` to where it belongs.
fn move_out(data: &Path, folder: &Path) -> io::Result<()> {
    let next = folder.join(NEXT);
    if next.try_exists()? {
        for entry in std::fs::read_dir(&next)? {
            let entry = entry?;
            rename(&entry.path(), &data.join(entry.file_name()))?;
        }
        durable_file::sync_dir(data);
        step(|| std::fs::remove_dir(&next))?;
    }
    rename(folder, &folder.with_extension(""))
}

/// Rename and make both names reach the disk.
fn rename(from: &Path, to: &PathBuf) -> io::Result<()> {
    step(|| std::fs::rename(from, to))?;
    if let Some(folder) = to.parent() {
        durable_file::sync_dir(folder);
    }
    Ok(())
}

/// Take one step. The tests end the app before one of their choice.
fn step(work: impl FnOnce() -> io::Result<()>) -> io::Result<()> {
    #[cfg(test)]
    tests::may_go_on()?;
    work()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::cell::Cell;

    /// How far an app gets that is to end in the middle of a replacement.
    #[derive(Clone, Copy)]
    enum Run {
        /// So many more steps are taken.
        Left(usize),
        /// It ended before a step.
        Ended,
    }

    thread_local! {
        static RUN: Cell<Option<Run>> = const { Cell::new(None) };
    }

    pub(super) fn may_go_on() -> io::Result<()> {
        match RUN.get() {
            None => return Ok(()),
            Some(Run::Left(left)) if left > 0 => RUN.set(Some(Run::Left(left - 1))),
            Some(_) => {
                RUN.set(Some(Run::Ended));
                return Err(io::Error::other("the app has ended"));
            }
        }
        Ok(())
    }

    /// Run `work` in an app that ends after `steps` steps of a replacement, and say
    /// whether it got to the end of `work`.
    pub(crate) fn ending_after<T>(steps: usize, work: impl FnOnce() -> T) -> (T, bool) {
        RUN.set(Some(Run::Left(steps)));
        let done = work();
        let ended = matches!(RUN.take(), Some(Run::Ended));
        (done, !ended)
    }

    #[test]
    fn databases_replaced_within_one_second_are_all_kept() {
        let dir = tempfile::TempDir::new().unwrap();
        for content in ["one", "two", "three"] {
            std::fs::write(dir.path().join("user.db"), content).unwrap();
            replace_database(dir.path(), Replacement::New).unwrap();
        }
        let mut kept: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|folder| std::fs::read_to_string(folder.unwrap().path().join("user.db")).unwrap())
            .collect();
        kept.sort();
        assert_eq!(kept, ["one", "three", "two"]);
    }
}
