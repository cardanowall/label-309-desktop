//! Opening the app's data, and what happens when that is not possible.
//!
//! The window always opens. If the data folder cannot be claimed or the database
//! cannot be opened, the core records the reason instead of ending the process,
//! and the webview shows it with the ways out: try again, open the copy the app
//! keeps of the database, or start a new one. The old one is moved, not deleted.
//! Until the data is open there is no [`AppState`], and only the few commands named
//! in [`crate::ipc::works_before_start`] are dispatched.
//!
//! The vault is never touched here. It is a file of its own, so a new database
//! costs the local lists but no key.

use std::io;
use std::path::Path;
use std::sync::{mpsc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde::Serialize;
use specta::Type;
use tauri::{AppHandle, Manager, Runtime};
use tauri_specta::Event as _;

use crate::data_folder::{ClaimError, DataFolder};
use crate::db::{self, Database};
use crate::durable_file;
use crate::ipc::events::KeysWithheldChanged;
use crate::menu;
use crate::open::scratch::OpenScratch;
use crate::paths::AppPaths;
use crate::replacement::{self, Replacement};
use crate::saves::Saves;
use crate::settings::{resolve_system_locale, SettingsStore};
use crate::state::AppState;
use crate::vault::keychain;

/// How often the background task re-runs the lifecycle-tracker reconcile after the
/// startup pass. It only re-attaches trackers for non-terminal Sent rows that lack
/// one (and re-fires the tx-hash poll), so a minute's cadence is ample — the SSE
/// trackers themselves carry the live lifecycle; this is purely the convergence
/// backstop. Matches the sync engine's base interval.
const LIFECYCLE_RECONCILE_INTERVAL: Duration = Duration::from_secs(60);

/// In every how many of those passes the gateways are asked whether what they confirmed
/// lately still is.
const CONFIRMED_EVERY: u32 = 5;

/// How often the copy of the user's data is brought up to date, if it changed.
const COPY_INTERVAL: Duration = Duration::from_secs(60 * 60);

/// How long the exit waits for the vault to lock and for running saves to remove
/// their unfinished files. Past it the process ends anyway: the plaintext of an
/// open preview has no name on the disk, and an unfinished save is removed at the
/// next start.
pub const EXIT_LIMIT: Duration = Duration::from_secs(2);

/// Why the app's data could not be opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "kebab-case")]
pub enum StartupProblem {
    /// Another running copy of the app uses the data folder.
    DataFolderInUse,
    /// The data folder cannot be created, read, or written.
    DataFolderUnavailable,
    /// The disk is full.
    DiskFull,
    /// A newer version of the app wrote the database.
    DatabaseNewer,
    /// The database file is damaged, or gone.
    DatabaseDamaged,
}

impl From<ClaimError> for StartupProblem {
    fn from(err: ClaimError) -> Self {
        match err {
            ClaimError::Held => Self::DataFolderInUse,
            ClaimError::Io(err) => err.into(),
        }
    }
}

impl From<io::Error> for StartupProblem {
    fn from(err: io::Error) -> Self {
        match err.kind() {
            io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => Self::DiskFull,
            _ => Self::DataFolderUnavailable,
        }
    }
}

impl From<db::OpenError> for StartupProblem {
    fn from(err: db::OpenError) -> Self {
        match err {
            db::OpenError::Newer { .. } => Self::DatabaseNewer,
            db::OpenError::Damaged(_) => Self::DatabaseDamaged,
            db::OpenError::DiskFull => Self::DiskFull,
            db::OpenError::Unavailable(_) => Self::DataFolderUnavailable,
        }
    }
}

/// What the webview needs to decide between the app and the recovery screen.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct StartupStatus {
    /// Why the data is not open, or `None` when it is.
    pub problem: Option<StartupProblem>,
    /// Where the data is, for the user to look at or make a copy of.
    pub data_folder: String,
    /// When the copy of the database was last up to date (unix seconds, decimal
    /// string). Only when the problem is the database, and there is a copy that can
    /// be opened instead.
    pub copy_saved_at: Option<String>,
}

/// Which database an attempt to open the data may use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Attempt {
    /// Only the one that is there, or a new one where there is none.
    ExistingDatabase,
    /// The copy of it, if the one that is there cannot be used.
    CopyIfUnusable,
    /// A new one, if the one that is there cannot be used.
    NewIfUnusable,
}

/// The outcome of the last attempt to open the app's data, managed from before
/// the first one.
pub struct Startup {
    paths: AppPaths,
    settings: SettingsStore,
    /// `None` before the first attempt. Held across a whole attempt, so two cannot
    /// run at once.
    outcome: Mutex<Option<Outcome>>,
}

type Outcome = Result<(), StartupProblem>;

impl Startup {
    /// The state before the first attempt.
    #[must_use]
    pub fn new(paths: AppPaths, settings: SettingsStore) -> Self {
        Self {
            paths,
            settings,
            outcome: Mutex::new(None),
        }
    }

    /// Where the app keeps its files.
    #[must_use]
    pub fn paths(&self) -> &AppPaths {
        &self.paths
    }

    fn status_of(&self, outcome: Outcome) -> StartupStatus {
        let problem = outcome.err();
        let copy_saved_at = match problem {
            Some(StartupProblem::DatabaseDamaged | StartupProblem::DatabaseNewer) => {
                db::spare::usable(self.paths.data())
            }
            _ => None,
        };
        StartupStatus {
            problem,
            data_folder: self.paths.data().display().to_string(),
            copy_saved_at: copy_saved_at.map(|at| at.to_string()),
        }
    }

    /// An attempt that panicked left no outcome of its own, so what is there still
    /// holds, and the way out of the recovery screen must keep working.
    fn lock(&self) -> MutexGuard<'_, Option<Outcome>> {
        self.outcome.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The outcome of the last attempt to open the app's data, or of the first one,
/// made now.
///
/// The first attempt waits for this question so that the window is there while it
/// runs: checking and migrating a database takes a moment, and an app that shows
/// nothing meanwhile looks as if it had not started. Blocks for as long as the
/// attempt takes, so not to be called on the main thread.
pub fn status<R: Runtime>(app: &AppHandle<R>) -> StartupStatus {
    let startup = app.state::<Startup>();
    let mut last = startup.lock();
    let outcome = last.unwrap_or_else(|| attempt_to_open(app, &startup, Attempt::ExistingDatabase));
    *last = Some(outcome);
    startup.status_of(outcome)
}

/// Open the app's data and start everything that works over it. Does nothing if
/// it is open already. Blocks like [`status`].
pub fn open<R: Runtime>(app: &AppHandle<R>, attempt: Attempt) -> StartupStatus {
    let startup = app.state::<Startup>();
    let mut last = startup.lock();
    let outcome = match *last {
        Some(Ok(())) => Ok(()),
        _ => attempt_to_open(app, &startup, attempt),
    };
    *last = Some(outcome);
    startup.status_of(outcome)
}

fn attempt_to_open<R: Runtime>(app: &AppHandle<R>, startup: &Startup, attempt: Attempt) -> Outcome {
    if app.try_state::<AppState>().is_some() {
        // An earlier attempt got this far and panicked later.
        return Ok(());
    }
    let language = || startup.settings.locale().resolve(resolve_system_locale());
    let spoken = language();
    let state = open_data(&startup.paths, startup.settings.clone(), attempt)?;
    // The window asks for the language again by itself.
    if language() != spoken {
        menu::relabel(app, language());
    }
    app.manage(state);
    begin_background_work(app);
    Ok(())
}

/// Claim the data folder and open what is in it.
fn open_data(
    paths: &AppPaths,
    settings: SettingsStore,
    attempt: Attempt,
) -> Result<AppState, StartupProblem> {
    let folder = DataFolder::claim(paths).map_err(noted)?;
    // Before the database, which may not open: opened content that an earlier run
    // could not clean up must not wait for that.
    remove_leftovers(&folder).map_err(noted)?;
    let db = open_database(folder.data(), attempt)?;
    // What was read before the folder was claimed may be old, or nothing at all. The app does
    // not start on settings that nobody has chosen: they say whom it may ask, and for what.
    settings.read_again().map_err(noted)?;
    let keychain = keychain::select(folder.data());
    AppState::open(folder, db, settings, keychain).map_err(noted)
}

/// Remove what a run that ended in the middle of a write left behind. That is
/// safe because `folder` is claimed: no other process is writing there, and
/// nothing in this one has started to.
fn remove_leftovers(folder: &DataFolder) -> io::Result<()> {
    Saves::new(folder.data())?.remove_abandoned()?;
    // What cannot be deleted there is downloaded content, and no reason not to start.
    let _ = OpenScratch::new(folder.cache())?.sweep();
    durable_file::remove_unfinished(folder.data())
}

/// Open the database, and if it is unusable and `attempt` says so, its copy or a new
/// one in its place.
fn open_database(data: &Path, attempt: Attempt) -> Result<Database, StartupProblem> {
    replacement::finish(data).map_err(noted)?;
    let err = match Database::open(data) {
        Ok(db) => return Ok(db),
        Err(err) => err,
    };
    let by = match attempt {
        Attempt::NewIfUnusable if err.is_about_the_file() => Replacement::New,
        Attempt::CopyIfUnusable if err.is_about_the_file() && db::spare::usable(data).is_some() => {
            Replacement::Copy
        }
        _ => return Err(noted(err)),
    };
    eprintln!("the database is replaced ({by:?}): {err}");
    replacement::replace_database(data, by).map_err(noted)?;
    Database::open(data).map_err(noted)
}

/// Write the cause down where a bug report can find it, and keep the reason. The
/// causes here are file-system and database errors; none carries content.
pub(crate) fn noted<E: std::fmt::Display + Into<StartupProblem>>(err: E) -> StartupProblem {
    eprintln!("the app's data could not be opened: {err}");
    err.into()
}

/// Start the engines that run over the managed [`AppState`]. The app always
/// begins locked, so what needs a key is left to the convergence after an unlock.
fn begin_background_work<R: Runtime>(app: &AppHandle<R>) {
    let state = app.state::<AppState>();
    crate::badge::follow(app);
    let to_window = app.clone();
    let tell = move |are_they| {
        let _ = KeysWithheldChanged(are_they).emit(&to_window);
    };
    state.provider_manager().tell_when_keys_are_withheld(tell);

    // Start the sync engine when there is an active provider and background sync
    // is enabled (the default). The engine reads only the public feed and touches
    // no secret, so it runs while the vault is locked.
    state.reconcile_sync(app);

    // Asking what became of a record that was sent and the Sent lifecycle-tracker
    // reconcile both need the key of a gateway, which is had only while the vault is open.
    // An unlock sets them going; the loop below only repeats them while it is open.

    // Re-run those keyed reconciles on a periodic interval (only while
    // unlocked) so a non-terminal row that could not start a tracker at first
    // (the SSE endpoint was briefly unavailable, or a slot was full and its
    // queue entry was later dropped) is retried — and the tx-hash poll
    // fallback re-fires for rows already on chain. It is idempotent (a row
    // that already has a live tracker is left alone). The preview-handle sweep
    // runs every tick regardless of lock state (it frees plaintext at its
    // TTL). Mirrors how the sync engine loop is spawned onto the async runtime.
    keep_a_copy(app.clone());
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let mut ticker = tokio::time::interval(LIFECYCLE_RECONCILE_INTERVAL);
        // The first tick is immediate, and an unlock has just done the same.
        ticker.tick().await;
        let mut pass = 0_u32;
        loop {
            ticker.tick().await;
            pass = pass.wrapping_add(1);
            let app = app.clone();
            // Both reconciles wait for the database, and for the keychain.
            let done = tauri::async_runtime::spawn_blocking(move || {
                let state = app.state::<AppState>();
                // The keyed reconciles run only while UNLOCKED, so the periodic
                // loop makes no provider-key keychain access on a locked app.
                // The gateways that owe an answer about a record come first: the
                // answer brings the record to Sent, where its tracker finds it.
                if state.is_unlocked() {
                    crate::publish::control::ask_about_all(&app, &state, pass.is_multiple_of(60));
                    if pass % CONFIRMED_EVERY == 1 {
                        state.look_after_confirmed(&app);
                    }
                    state.reconcile_lifecycle_trackers(&app);
                    state.provider_manager().remove_unused_keys();
                }
                state.remove_unused_copies();
                // Sweep expired candidate identity seeds, so an
                // abandoned create ceremony's seed is reaped at its TTL rather
                // than sitting in memory until the next ceremony op or a lock.
                state.candidate_registry().sweep_expired();
            });
            let _ = done.await;
        }
    });
}

/// Bring the copy of the user's data up to date now and then. The first time is
/// right away: the database has just been found sound.
fn keep_a_copy<R: Runtime>(app: AppHandle<R>) {
    tauri::async_runtime::spawn(async move {
        let mut ticker = tokio::time::interval(COPY_INTERVAL);
        loop {
            ticker.tick().await;
            let db = app.state::<AppState>().db().clone();
            let copied = tauri::async_runtime::spawn_blocking(move || db.copy_if_changed()).await;
            if let Ok(Err(err)) = copied {
                eprintln!("the copy of the database was not brought up to date: {err}");
            }
        }
    });
}

/// Leave nothing decrypted behind when the app exits.
///
/// Locking drops the session, every open item with its plaintext, and every running
/// open; the saves still running see the lock and remove their unfinished files.
/// It runs on a thread of its own because the lock waits for a signature or a
/// decryption in progress, and the exit must not hang on one.
pub fn close<R: Runtime>(app: &AppHandle<R>) {
    // Before the thread, which may have to wait for its turn to lock.
    if let Some(state) = app.try_state::<AppState>() {
        state.saves().refuse_new();
    }
    let app = app.clone();
    let (done, closed) = mpsc::channel();
    std::thread::spawn(move || {
        if let Some(state) = app.try_state::<AppState>() {
            state.lock_session();
            state.saves().finish_within(EXIT_LIMIT);
        }
        let _ = done.send(());
    });
    let _ = closed.recv_timeout(EXIT_LIMIT);
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::publish::QUARANTINE_DIR;
    use crate::replacement::tests::ending_after;
    use crate::secret::SecretInput;
    use crate::vault::keychain::MockKeychain;
    use crate::vault::protection::UnlockMode;
    use crate::vault::VaultManager;
    use tempfile::TempDir;

    fn paths_in(dir: &TempDir) -> AppPaths {
        AppPaths::new(dir.path().join("data"), dir.path().join("cache"))
    }

    fn open_in(dir: &TempDir, attempt: Attempt) -> Result<AppState, StartupProblem> {
        let paths = paths_in(dir);
        let settings = SettingsStore::new(paths.data());
        open_data(&paths, settings, attempt)
    }

    /// The problem that keeps the data in `dir` from opening.
    fn problem_in(dir: &TempDir, attempt: Attempt) -> StartupProblem {
        open_in(dir, attempt).err().expect("the data must not open")
    }

    fn set_aside_folders(dir: &TempDir) -> Vec<std::path::PathBuf> {
        std::fs::read_dir(paths_in(dir).data())
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| {
                path.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with("database-set-aside-")
            })
            .collect()
    }

    /// The data folder of an app that ran before, with a database that is none.
    fn with_damaged_database(dir: &TempDir) -> std::path::PathBuf {
        let data = paths_in(dir).data().to_path_buf();
        std::fs::create_dir_all(data.join(QUARANTINE_DIR)).unwrap();
        let file = data.join("user.db");
        if file.exists() {
            crate::fixtures::wait_until_closed(&file);
        }
        std::fs::write(&file, b"not a database").unwrap();
        file
    }

    #[test]
    fn a_second_copy_is_refused_while_the_first_one_runs() {
        let dir = TempDir::new().unwrap();
        let first = open_in(&dir, Attempt::ExistingDatabase).unwrap();
        for attempt in [Attempt::ExistingDatabase, Attempt::NewIfUnusable] {
            assert_eq!(problem_in(&dir, attempt), StartupProblem::DataFolderInUse);
        }
        drop(first);
        open_in(&dir, Attempt::ExistingDatabase).expect("opens once the first copy is gone");
    }

    #[test]
    fn a_damaged_database_is_replaced_only_when_asked_and_is_kept() {
        let dir = TempDir::new().unwrap();
        let file = with_damaged_database(&dir);
        let data = paths_in(&dir).data().to_path_buf();
        let passphrase = SecretInput::new("correct horse battery staple".to_string());
        let vault = VaultManager::new(data.clone(), Arc::new(MockKeychain::new()));
        vault
            .create(UnlockMode::Passphrase, Some(&passphrase))
            .unwrap();
        let vault_file = crate::vault::format::vault_path(&data);
        let vault_bytes = std::fs::read(&vault_file).unwrap();
        std::fs::write(data.join("user.db-wal"), b"changes").unwrap();
        std::fs::write(data.join(QUARANTINE_DIR).join("j1.ct"), b"sealed").unwrap();

        assert_eq!(
            problem_in(&dir, Attempt::ExistingDatabase),
            StartupProblem::DatabaseDamaged
        );
        assert_eq!(std::fs::read(&file).unwrap(), b"not a database");
        assert!(set_aside_folders(&dir).is_empty());

        let state = open_in(&dir, Attempt::NewIfUnusable).expect("opens with a new database");
        assert!(state.db().get().is_ok());
        assert_eq!(std::fs::read(&vault_file).unwrap(), vault_bytes);
        assert!(state.vault().unlock_passphrase(&passphrase).is_ok());
        assert_set_aside(&dir);
    }

    #[test]
    fn setting_a_database_aside_survives_an_interruption_at_any_point() {
        for steps in 0.. {
            let dir = TempDir::new().unwrap();
            let file = with_damaged_database(&dir);
            let data = paths_in(&dir).data().to_path_buf();
            std::fs::write(data.join("user.db-wal"), b"changes").unwrap();
            std::fs::write(data.join(QUARANTINE_DIR).join("j1.ct"), b"sealed").unwrap();
            let (opened, whole) =
                ending_after(steps, || open_in(&dir, Attempt::NewIfUnusable).is_ok());
            assert_eq!(opened, whole);

            match open_in(&dir, Attempt::ExistingDatabase) {
                Ok(state) => {
                    assert!(state.db().get().is_ok());
                    assert_ne!(std::fs::read(&file).unwrap(), b"not a database");
                    assert_set_aside(&dir);
                }
                // Before the first file moved, nothing was decided.
                Err(problem) => {
                    assert_eq!(problem, StartupProblem::DatabaseDamaged, "{steps}");
                    assert_eq!(std::fs::read(&file).unwrap(), b"not a database");
                    assert!(set_aside_folders(&dir).is_empty());
                }
            }
            if whole {
                assert!(steps > 5, "too few to have tried every one");
                break;
            }
        }
    }

    /// One folder, complete, with what [`with_damaged_database`] and the tests
    /// over it wrote.
    fn assert_set_aside(dir: &TempDir) {
        let aside = set_aside_folders(dir);
        assert_eq!(aside.len(), 1);
        assert_eq!(aside[0].extension(), None, "it is complete");
        let read = |name: &str| std::fs::read(aside[0].join(name)).unwrap();
        assert_eq!(read("user.db"), b"not a database");
        assert_eq!(read("user.db-wal"), b"changes");
        assert_eq!(read(&format!("{QUARANTINE_DIR}/j1.ct")), b"sealed");
    }

    /// What is wrong with the database of [`with_a_copy_of_a_lost_database`].
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Lost {
        Damaged,
        Emptied,
        Gone,
    }

    /// The data folder of an app that ran before. The copy of its database knows a
    /// blocked sender, a publish that was begun and one that was handed to the gateway.
    /// The database itself is lost, but for the changes beside it. Another publish was
    /// begun after the copy.
    fn with_a_copy_of_a_lost_database(dir: &TempDir, lost: Lost) {
        {
            let state = open_in(dir, Attempt::ExistingDatabase).unwrap();
            block_somebody(&state);
            let conn = state.db().get().unwrap();
            db::providers::insert(&conn, &crate::fixtures::provider("p1", true)).unwrap();
            begin_publish(&state, "begun");
            begin_publish(&state, "handed-over");
            db::publications::set_may_be_published(&conn, "handed-over", 0, true).unwrap();
            assert!(state.db().copy_if_changed().unwrap());
        }
        let file = with_damaged_database(dir);
        let data = file.parent().unwrap();
        match lost {
            Lost::Damaged => {}
            Lost::Emptied => std::fs::write(&file, b"").unwrap(),
            Lost::Gone => std::fs::remove_file(&file).unwrap(),
        }
        std::fs::write(data.join("user.db-wal"), b"changes").unwrap();
        std::fs::write(data.join(QUARANTINE_DIR).join("later.ct"), b"sealed").unwrap();
    }

    fn begin_publish(state: &AppState, id: &str) {
        let publication = crate::fixtures::publication(id, "p1");
        let mut conn = state.db().get().unwrap();
        let parts = [crate::fixtures::part(1)];
        db::publications::insert(&mut conn, &publication, &parts, None).unwrap();
    }

    fn block_somebody(state: &AppState) {
        let conn = state.db().get().unwrap();
        db::inbox::block_sender(&conn, "ab", true).unwrap();
    }

    fn blocked(state: &AppState) -> usize {
        let conn = state.db().get().unwrap();
        let shown = crate::provider::shown(&conn).unwrap();
        db::inbox::list_blocked_senders(&conn, shown).unwrap().len()
    }

    /// The copy took the place of the lost database. All there was of that is kept,
    /// the sealed file of a publish that the copy does not know among it.
    fn assert_restored(dir: &TempDir, state: &AppState, lost: Lost) {
        assert_eq!(blocked(state), 1);
        let aside = set_aside_folders(dir);
        assert_eq!(aside.len(), 1);
        assert_eq!(aside[0].extension(), None, "it is complete");
        let kept = |name: &str| std::fs::read(aside[0].join(name)).ok();
        let expected = match lost {
            Lost::Damaged => Some(b"not a database".to_vec()),
            Lost::Emptied => Some(Vec::new()),
            Lost::Gone => None,
        };
        assert_eq!(kept("user.db"), expected);
        assert_eq!(kept("user.db-wal").unwrap(), b"changes");
        assert_eq!(
            kept(&format!("{QUARANTINE_DIR}/later.ct")).unwrap(),
            b"sealed"
        );
        // They may have been published or cancelled since the copy was made. The user
        // decides about each.
        let conn = state.db().get().unwrap();
        let left = db::publications::list(&conn).unwrap();
        let left: Vec<_> = left
            .iter()
            .map(|publication| (publication.id.as_str(), publication.wish))
            .collect();
        let undecided = db::publications::Wish::Unknown;
        assert_eq!(left, [("begun", undecided), ("handed-over", undecided)]);
    }

    #[test]
    fn the_copy_takes_the_place_of_a_lost_database_when_asked() {
        for lost in [Lost::Damaged, Lost::Emptied, Lost::Gone] {
            let dir = TempDir::new().unwrap();
            with_a_copy_of_a_lost_database(&dir, lost);
            let copy = paths_in(&dir).data().join("user.copy.db");
            let before = std::fs::read(&copy).unwrap();
            assert_eq!(
                problem_in(&dir, Attempt::ExistingDatabase),
                StartupProblem::DatabaseDamaged,
                "{lost:?}"
            );
            assert_eq!(std::fs::read(&copy).unwrap(), before);
            let state = open_in(&dir, Attempt::CopyIfUnusable).expect("opens the copy");
            assert_restored(&dir, &state, lost);
        }
    }

    #[test]
    fn restoring_the_copy_survives_an_interruption_at_any_point() {
        for lost in [Lost::Damaged, Lost::Emptied, Lost::Gone] {
            for steps in 0.. {
                let dir = TempDir::new().unwrap();
                with_a_copy_of_a_lost_database(&dir, lost);
                let (opened, whole) =
                    ending_after(steps, || open_in(&dir, Attempt::CopyIfUnusable).is_ok());
                assert_eq!(opened, whole);
                let state = match open_in(&dir, Attempt::ExistingDatabase) {
                    Ok(state) => state,
                    // Before the first file moved, nothing was decided: the user is
                    // asked again.
                    Err(problem) => {
                        assert_eq!(problem, StartupProblem::DatabaseDamaged, "{steps}");
                        assert!(set_aside_folders(&dir).is_empty());
                        open_in(&dir, Attempt::CopyIfUnusable).unwrap()
                    }
                };
                assert_restored(&dir, &state, lost);
                if whole {
                    assert!(steps > 5, "too few to have tried every one");
                    break;
                }
            }
        }
    }

    #[test]
    fn a_copy_that_cannot_be_opened_is_not_offered_and_moves_nothing() {
        let dir = TempDir::new().unwrap();
        with_a_copy_of_a_lost_database(&dir, Lost::Damaged);
        let data = paths_in(&dir).data().to_path_buf();
        let paths = paths_in(&dir);
        let settings = SettingsStore::new(paths.data());
        let startup = Startup::new(paths, settings);
        let damaged = Err(StartupProblem::DatabaseDamaged);
        assert!(startup.status_of(damaged).copy_saved_at.is_some());
        let no_disk = Err(StartupProblem::DiskFull);
        assert_eq!(startup.status_of(no_disk).copy_saved_at, None);

        std::fs::write(data.join("user.copy.db"), b"not a database either").unwrap();
        assert_eq!(startup.status_of(damaged).copy_saved_at, None);
        assert_eq!(
            problem_in(&dir, Attempt::CopyIfUnusable),
            StartupProblem::DatabaseDamaged
        );
        assert!(set_aside_folders(&dir).is_empty());
    }

    #[test]
    fn opened_content_is_cleaned_up_even_if_the_database_does_not_open() {
        let dir = TempDir::new().unwrap();
        with_damaged_database(&dir);
        let user = TempDir::new().unwrap();
        let saves = Saves::new(paths_in(&dir).data()).unwrap();
        saves.abandon_for_test(&user.path().join("letter.pdf"), b"secret");
        assert_eq!(std::fs::read_dir(user.path()).unwrap().count(), 1);

        problem_in(&dir, Attempt::ExistingDatabase);
        assert_eq!(std::fs::read_dir(user.path()).unwrap().count(), 0);
    }

    #[test]
    fn a_database_that_opens_is_never_set_aside() {
        let dir = TempDir::new().unwrap();
        let state = open_in(&dir, Attempt::ExistingDatabase).unwrap();
        // The copy is of the time before the change.
        assert!(state.db().copy_if_changed().unwrap());
        block_somebody(&state);
        drop(state);
        for attempt in [Attempt::NewIfUnusable, Attempt::CopyIfUnusable] {
            let state = open_in(&dir, attempt).unwrap();
            assert_eq!(blocked(&state), 1);
            assert!(set_aside_folders(&dir).is_empty());
        }
    }

    #[test]
    fn a_folder_that_cannot_be_used_is_named_as_the_problem() {
        let dir = TempDir::new().unwrap();
        std::fs::write(dir.path().join("data"), b"a file in the way").unwrap();
        assert_eq!(
            problem_in(&dir, Attempt::NewIfUnusable),
            StartupProblem::DataFolderUnavailable
        );
    }

    /// It says whether the app may ask anybody for anything.
    #[test]
    fn the_app_starts_with_the_settings_that_were_chosen() {
        let dir = TempDir::new().unwrap();
        let paths = paths_in(&dir);
        let file = paths.data().join("settings.json");
        std::fs::create_dir_all(&file).unwrap();
        let settings = SettingsStore::new(paths.data());
        let attempt = || open_data(&paths, settings.clone(), Attempt::ExistingDatabase);
        assert!(attempt().is_err());
        std::fs::remove_dir(&file).unwrap();
        std::fs::write(&file, b"{\"sync_enabled\": false}").unwrap();
        assert!(!attempt().unwrap().settings().sync_enabled());
    }

    #[test]
    fn a_retry_opens_the_app_once_the_cause_is_gone() {
        let dir = TempDir::new().unwrap();
        let file = with_damaged_database(&dir);
        let app = crate::state::testing::app();
        let paths = paths_in(&dir);
        let settings = SettingsStore::new(paths.data());
        app.manage(Startup::new(paths, settings));

        // The first question makes the first attempt, and only the first does.
        let first = status(app.handle());
        assert_eq!(first.problem, Some(StartupProblem::DatabaseDamaged));
        assert!(app.try_state::<AppState>().is_none());

        std::fs::remove_file(file).unwrap();
        assert_eq!(status(app.handle()), first);
        assert!(app.try_state::<AppState>().is_none());

        let opened = open(app.handle(), Attempt::ExistingDatabase);
        assert_eq!(opened.problem, None);
        assert!(app.try_state::<AppState>().is_some());
        // Asking again changes nothing.
        assert_eq!(open(app.handle(), Attempt::NewIfUnusable), opened);
        assert_eq!(status(app.handle()), opened);
    }

    #[test]
    fn closing_locks_the_vault_and_frees_what_is_open() {
        let dir = TempDir::new().unwrap();
        let app = crate::state::testing::app();
        let state = open_in(&dir, Attempt::ExistingDatabase).unwrap();
        let passphrase = SecretInput::new("correct horse battery staple".to_string());
        let live = state.create_vault(UnlockMode::Passphrase, Some(&passphrase), 0);
        assert!(live.unwrap());
        let source =
            crate::open::PreviewSource::Buffered(zeroize::Zeroizing::new(b"opened".to_vec()));
        state
            .opened()
            .hold(crate::open::opened::tests::item(
                state.unlock_generation(),
                source,
                crate::open::detect::PreviewRender::Text,
            ))
            .unwrap();
        assert_eq!(state.opened().count(), 1);
        app.manage(state);

        close(app.handle());
        let state = app.state::<AppState>();
        assert!(!state.is_unlocked());
        assert_eq!(state.opened().count(), 0);
    }

    #[test]
    fn no_save_begins_while_the_exit_waits_for_the_lock() {
        let (dir, user) = (TempDir::new().unwrap(), TempDir::new().unwrap());
        let app = crate::state::testing::app();
        let state = open_in(&dir, Attempt::ExistingDatabase).unwrap();
        let passphrase = SecretInput::new("correct horse battery staple".to_string());
        let live = state.create_vault(UnlockMode::Passphrase, Some(&passphrase), 0);
        assert!(live.unwrap());
        app.manage(state);

        let state = app.state::<AppState>();
        let generation = state.unlock_generation();
        let file = user.path().join("letter.pdf");
        let place = crate::saves::Destination::chosen(file.clone());
        state
            .with_session(|_| {
                // The lock has to wait for this very session.
                close(app.handle());
                let live = || state.unlock_generation() == generation;
                assert!(live());
                assert!(state.saves().write(&place, &live, |_| Ok(())).is_err());
                Ok(())
            })
            .unwrap();
        assert!(!file.exists());
    }

    #[test]
    fn an_attempt_that_panicked_can_be_repeated() {
        let dir = TempDir::new().unwrap();
        let app = crate::state::testing::app();
        let paths = paths_in(&dir);
        let settings = SettingsStore::new(paths.data());
        app.manage(Startup::new(paths, settings));

        let handle = app.handle().clone();
        let attempt = std::thread::spawn(move || {
            let startup = handle.state::<Startup>();
            let _held = startup.lock();
            panic!("in the middle of an attempt");
        });
        assert!(attempt.join().is_err());

        let opened = open(app.handle(), Attempt::ExistingDatabase);
        assert_eq!(opened.problem, None);
    }
}
