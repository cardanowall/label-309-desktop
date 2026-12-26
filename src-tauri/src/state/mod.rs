//! The state of the core, which every command works on.
//!
//! [`AppState`] puts the parts of the app together, and hands most of them out as they
//! are. What takes more than one of them is here by concern:
//!
//! - [`session`]: whether the vault is open, and what is done with it while it is;
//! - [`balance`]: following the balance of the active gateway;
//! - [`reading`]: reading the feed, and looking in it for messages;
//! - [`gateways`]: changing the gateways;
//! - [`archive`]: writing an archive of all of it, and taking one over;
//! - [`tracking`]: following what was published until it is final.
//!
//! Each keeps its own locks to itself.

mod archive;
mod balance;
mod gateways;
#[cfg(test)]
mod keychain_tests;
mod quiet;
mod reading;
mod session;
mod tracking;

use std::io;
use std::sync::{Arc, Mutex};

use crate::cache::CiphertextCache;
use crate::data_folder::DataFolder;
use crate::db::Database;
use crate::downloads::Downloads;
use crate::files::ChosenFiles;
use crate::open::opened::OpenedItems;
use crate::open::scratch::OpenScratch;
use crate::provider::ProviderManager;
use crate::publish::offers::Offers;
use crate::publish::quotes::SeenQuotes;
use crate::publish::running::RunningPublishes;
use crate::publish::PublishQuarantine;
use crate::saves::Saves;
use crate::settings::SettingsStore;
use crate::vault::candidate::CandidateRegistry;
use crate::vault::keychain::KeychainStore;
use crate::vault::VaultManager;
use crate::worker::WorkerPool;

pub use archive::{Comparison, GatewayName, Keys, Taken, Wanted};
pub(crate) use quiet::being_replaced;
pub use session::{LockState, LockStatus};
pub use tracking::{MAX_LIFECYCLE_POLLS, MAX_LIFECYCLE_TRACKERS};

/// The threads for short work that blocks, such as a request for a balance. What takes
/// long does not take one of them: a stream has a thread of its own, uploads have a pool
/// of their own and downloads a queue.
const WORKER_POOL_SIZE: usize = 4;

/// How many publishes may upload at a time, the ones resumed after a restart included.
const MAX_RUNNING_UPLOADS: usize = 2;

/// Everything the commands share, managed by Tauri.
pub struct AppState {
    lock: session::Lock,
    balance: balance::Balance,
    reading: reading::Reading,
    tracking: tracking::Tracking,
    /// Held while a gateway is changed or removed, and while a publication begins on one
    /// ([`while_gateways_stay`](Self::while_gateways_stay)). Only for looking and writing,
    /// never while waiting for a gateway.
    gateway_changes: Mutex<()>,
    settings: SettingsStore,
    /// The one of the system. The vault and the gateways have their secrets in it.
    keychain: Arc<dyn KeychainStore>,
    vault: VaultManager,
    /// What was read from the feeds, and what the app remembers. Nothing in it is secret.
    db: Database,
    /// Downloaded content, as it was downloaded: only what is encrypted stays.
    cache: CiphertextCache,
    worker: WorkerPool,
    /// The pool of publishes, which may upload gigabytes. With one of their own they do
    /// not keep the short calls waiting.
    uploads: WorkerPool,
    /// The gateways and their keys, which are in the keychain.
    provider_manager: ProviderManager,
    /// The items the window has open, with their verified content. A lock closes them.
    /// **Lock order:** never take the lock state while an item is being held or read.
    opened: OpenedItems,
    /// The queue of content downloads. A lock cancels those that were to open an item, so
    /// the decryption of gigabytes stops at its next chunk.
    downloads: Downloads,
    /// The seeds of identities that are being made and that the user has not taken into
    /// the vault yet. A lock forgets them.
    candidate_registry: CandidateRegistry,
    /// The archive the user has open, with whatever is secret in it. A lock puts it away.
    archive: archive::OpenArchive,
    /// The files the user chose, by the numbers the window knows them by.
    files: ChosenFiles,
    /// The prices the user was shown, until one is confirmed. Nothing in them is secret,
    /// and one from before a lock is refused when it is taken up.
    offers: Offers,
    /// Where the sealed copies of the files are that are being published. Nobody but
    /// their recipients can read them, so a lock leaves them there.
    quarantine: PublishQuarantine,
    /// Where an open puts its files: unfinished downloads, and decrypted content that is
    /// too large for the memory. The latter have no name and live as long as the item is
    /// open.
    open_scratch: OpenScratch,
    /// The publications that are running. Nothing in it is secret, so a lock leaves it.
    publishes: RunningPublishes,
    /// The quotes that records were sent under.
    seen_quotes: SeenQuotes,
    /// Writes the files that the user wants, and cleans up after the writes that did not
    /// finish. Nothing is published either while none may begin
    /// ([`keep_quiet`](Self::keep_quiet)).
    saves: Saves,
    /// The claim on the folders everything above lives in, held as long as the state is.
    folder: DataFolder,
}

impl AppState {
    /// Put the app's state together over `folder` and the database opened in it.
    /// The app always begins locked.
    ///
    /// # Errors
    ///
    /// Returns an I/O error if a folder inside `folder` cannot be created.
    pub fn open(
        folder: DataFolder,
        db: Database,
        settings: SettingsStore,
        keychain: Arc<dyn KeychainStore>,
    ) -> io::Result<Self> {
        let quarantine = PublishQuarantine::new(folder.data())?;
        // The folder is held, so no publication of another process writes here.
        if let Ok(conn) = db.get() {
            let _ = crate::db::publications::remove_ended(&conn);
            quarantine.remove_unused(&RunningPublishes::default(), |id| {
                crate::db::publications::sealed_files(&conn, id)
            });
        }
        let saves = Saves::new(folder.data())?;
        let cache = CiphertextCache::new(folder.cache())?;
        let open_scratch = OpenScratch::new(folder.cache())?;
        let vault = VaultManager::new(folder.data().to_path_buf(), Arc::clone(&keychain));
        let provider_manager = ProviderManager::new(db.clone(), Arc::clone(&keychain));

        let lock = session::Lock::default();
        Ok(Self {
            folder,
            opened: OpenedItems::new(lock.generation()),
            lock,
            balance: balance::Balance::default(),
            reading: reading::Reading::default(),
            tracking: tracking::Tracking::default(),
            gateway_changes: Mutex::new(()),
            settings,
            keychain,
            vault,
            db,
            cache,
            worker: WorkerPool::new(WORKER_POOL_SIZE),
            uploads: WorkerPool::new(MAX_RUNNING_UPLOADS),
            provider_manager,
            downloads: Downloads::default(),
            candidate_registry: CandidateRegistry::new(),
            archive: archive::OpenArchive::default(),
            files: ChosenFiles::default(),
            offers: Offers::default(),
            quarantine,
            open_scratch,
            saves,
            publishes: RunningPublishes::default(),
            seen_quotes: SeenQuotes::default(),
        })
    }

    /// The non-secret settings store.
    #[must_use]
    pub fn settings(&self) -> &SettingsStore {
        &self.settings
    }

    /// The keychain of the system.
    #[must_use]
    pub fn keychain(&self) -> &dyn KeychainStore {
        &*self.keychain
    }

    /// The vault manager.
    #[must_use]
    pub fn vault(&self) -> &VaultManager {
        &self.vault
    }

    /// The local SQLite mirror + repositories.
    #[must_use]
    pub fn db(&self) -> &Database {
        &self.db
    }

    /// The content-addressed ciphertext cache.
    #[must_use]
    pub fn cache(&self) -> &CiphertextCache {
        &self.cache
    }

    /// The blocking worker pool.
    #[must_use]
    pub fn worker(&self) -> &WorkerPool {
        &self.worker
    }

    /// The pool publishes upload in.
    #[must_use]
    pub fn uploads(&self) -> &WorkerPool {
        &self.uploads
    }

    /// The provider manager.
    #[must_use]
    pub fn provider_manager(&self) -> &ProviderManager {
        &self.provider_manager
    }

    /// The Cardano network the active provider serves (from its last health
    /// snapshot), defaulting to mainnet. The standalone verifier reads this to
    /// resolve a transaction on the matching public explorer.
    #[must_use]
    pub fn active_network(&self) -> crate::network::DeploymentNetwork {
        self.provider_manager.active_network()
    }

    /// The files the user chose since the app was started.
    #[must_use]
    pub fn files(&self) -> &ChosenFiles {
        &self.files
    }

    /// The prices the user was shown and can confirm.
    #[must_use]
    pub fn offers(&self) -> &Offers {
        &self.offers
    }

    /// Where the sealed copies of files are until they are stored.
    #[must_use]
    pub fn quarantine(&self) -> &PublishQuarantine {
        &self.quarantine
    }

    /// The streaming-open scratch directory (cache-miss ciphertext temps + the
    /// plaintext spill).
    #[must_use]
    pub fn open_scratch(&self) -> &OpenScratch {
        &self.open_scratch
    }

    /// The folders of the app, held for as long as it runs.
    #[must_use]
    pub fn folder(&self) -> &DataFolder {
        &self.folder
    }

    /// The writer of opened content to files the user chose.
    #[must_use]
    pub fn saves(&self) -> &Saves {
        &self.saves
    }

    /// The queue of content downloads.
    #[must_use]
    pub fn downloads(&self) -> &Downloads {
        &self.downloads
    }

    /// The publications that are running.
    #[must_use]
    pub fn publishes(&self) -> &RunningPublishes {
        &self.publishes
    }

    /// The quotes that records were sent under.
    #[must_use]
    pub fn seen_quotes(&self) -> &SeenQuotes {
        &self.seen_quotes
    }

    /// The items the window has open.
    #[must_use]
    pub fn opened(&self) -> &OpenedItems {
        &self.opened
    }

    /// The candidate-identity registry (the create-ceremony's preview /
    /// regenerate / seed-backup seeds). Read access for the candidate commands
    /// and the lifecycle sweep.
    #[must_use]
    pub fn candidate_registry(&self) -> &crate::vault::candidate::CandidateRegistry {
        &self.candidate_registry
    }

    /// Remove the sealed copies of files that no publication needs any more.
    pub fn remove_unused_copies(&self) {
        if let Ok(conn) = self.db.get() {
            self.quarantine.remove_unused(&self.publishes, |id| {
                crate::db::publications::sealed_files(&conn, id)
            });
        }
    }

    /// Forget everything the page in the window had going: its open items, its archive and
    /// its downloads. Called when a page starts loading, for whatever comes next knows
    /// neither their tokens nor their ids.
    pub fn forget_page(&self) {
        // Cancelled first: an open that is just ending then sees it is not wanted,
        // or has its item in place to be closed here.
        self.downloads.cancel_all();
        self.opened.close_all();
        self.forget_archive();
    }
}

/// The state the tests of every module run over: the real one, in a folder of its
/// own, with an in-memory keychain.
#[cfg(test)]
pub(crate) mod testing {
    use super::*;
    use crate::paths::AppPaths;
    use crate::secret::SecretInput;
    use crate::vault::errors::VaultError;
    use crate::vault::keychain::MockKeychain;
    use crate::vault::protection::UnlockMode;
    use crate::vault::session::UnlockedSession;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{mpsc, Arc};
    use tauri::Manager as _;
    use tempfile::TempDir;

    /// A locked state without a vault. The folder goes away with the `TempDir`.
    pub(crate) fn app_state() -> (TempDir, AppState) {
        app_state_with_keychain(Arc::new(MockKeychain::new()))
    }

    /// The same, with `keychain` as the one of the system.
    pub(crate) fn app_state_with_keychain(keychain: Arc<dyn KeychainStore>) -> (TempDir, AppState) {
        let dir = TempDir::new().expect("temp dir");
        let state = app_state_at(dir.path(), keychain);
        (dir, state)
    }

    /// The state of the app started over the folder at `path`.
    pub(crate) fn app_state_at(
        path: &std::path::Path,
        keychain: Arc<dyn KeychainStore>,
    ) -> AppState {
        let paths = AppPaths::new(path.to_path_buf(), path.to_path_buf());
        let folder = DataFolder::claim(&paths).expect("claim the folder");
        let settings = SettingsStore::new(folder.data());
        let db = Database::open(folder.data()).expect("open the database");
        AppState::open(folder, db, settings, keychain).expect("open the state")
    }

    /// The session of a vault that is made for it.
    pub(crate) fn unlocked_session(state: &AppState) -> UnlockedSession {
        let passphrase = SecretInput::new("correct horse battery staple".to_string());
        let created = state
            .vault()
            .create(UnlockMode::Passphrase, Some(&passphrase));
        created.expect("create the vault")
    }

    /// Unlock it, with a vault that is made for that.
    pub(crate) fn unlock(state: &AppState) {
        let session = unlocked_session(state);
        let (_, installed) = state.try_install_session(session, state.unlock_generation());
        assert!(installed);
    }

    /// Add the gateway `id`, without a key, and make it the active one.
    pub(crate) fn add_active_gateway(state: &AppState, id: &str) {
        use crate::db::providers;
        let conn = state.db().get().expect("a connection");
        providers::insert(&conn, &crate::fixtures::provider(id, false)).expect("add");
        providers::set_active(&conn, id).expect("make it the active one");
    }

    /// A record in Sent that went to the gateway `provider_id`.
    pub(crate) fn sent_row(
        poe_id: &str,
        provider_id: &str,
        status: &str,
    ) -> crate::db::models::SentRow {
        crate::db::models::SentRow {
            provider_id: Some(provider_id.to_string()),
            ..crate::fixtures::sent(poe_id, status)
        }
    }

    /// A keychain that counts how often the key of a gateway is read from it.
    pub(crate) struct CountingKeychain {
        pub(crate) inner: MockKeychain,
        pub(crate) reads: Arc<AtomicUsize>,
    }

    impl KeychainStore for CountingKeychain {
        fn set_secret(&self, service: &str, user: &str, secret: &[u8]) -> Result<(), VaultError> {
            self.inner.set_secret(service, user, secret)
        }

        fn get_secret(
            &self,
            service: &str,
            user: &str,
        ) -> Result<Option<zeroize::Zeroizing<Vec<u8>>>, VaultError> {
            if service == crate::provider::KC_SERVICE_PROVIDER {
                self.reads.fetch_add(1, Ordering::SeqCst);
            }
            self.inner.get_secret(service, user)
        }

        fn delete_credential(&self, service: &str, user: &str) -> Result<(), VaultError> {
            self.inner.delete_credential(service, user)
        }
    }

    /// A keychain that gives the key of a gateway only when it is allowed to.
    pub(crate) struct SlowKeychain {
        inner: MockKeychain,
        is_asked: Mutex<mpsc::Sender<()>>,
        may_answer: Mutex<mpsc::Receiver<()>>,
    }

    impl SlowKeychain {
        /// The keychain, what says that it is asked for a key, and what lets it answer.
        pub(crate) fn new() -> (Self, mpsc::Receiver<()>, mpsc::Sender<()>) {
            let (asked, is_asked) = mpsc::channel();
            let (answer, may_answer) = mpsc::channel();
            let keychain = Self {
                inner: MockKeychain::new(),
                is_asked: Mutex::new(asked),
                may_answer: Mutex::new(may_answer),
            };
            (keychain, is_asked, answer)
        }
    }

    impl KeychainStore for SlowKeychain {
        fn set_secret(&self, service: &str, user: &str, secret: &[u8]) -> Result<(), VaultError> {
            self.inner.set_secret(service, user, secret)
        }

        fn get_secret(
            &self,
            service: &str,
            user: &str,
        ) -> Result<Option<zeroize::Zeroizing<Vec<u8>>>, VaultError> {
            let found = self.inner.get_secret(service, user);
            if service != crate::provider::KC_SERVICE_PROVIDER {
                return found;
            }
            self.is_asked.lock().unwrap().send(()).unwrap();
            self.may_answer.lock().unwrap().recv().unwrap();
            found
        }

        fn delete_credential(&self, service: &str, user: &str) -> Result<(), VaultError> {
            self.inner.delete_credential(service, user)
        }
    }

    /// An app without a window that can emit what the real one does.
    pub(crate) fn app() -> tauri::App<tauri::test::MockRuntime> {
        use tauri::test::{mock_builder, mock_context, noop_assets};
        let app = mock_builder()
            .build(mock_context(noop_assets()))
            .expect("mock app");
        crate::with_events(tauri_specta::Builder::new())
            .mount_events(&app)
            .expect("mount the events");
        app
    }

    /// The same, managing `state`.
    pub(crate) fn app_with(state: AppState) -> tauri::App<tauri::test::MockRuntime> {
        let app = app();
        app.manage(state);
        app
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::testing::{add_active_gateway, app_state_at};
    use crate::db::publications;
    use crate::vault::keychain::MockKeychain;
    use tempfile::TempDir;

    #[test]
    fn what_no_publication_needs_is_gone_after_the_next_start() {
        let dir = TempDir::new().unwrap();
        let open = || app_state_at(dir.path(), Arc::new(MockKeychain::new()));
        let paths = {
            let s = open();
            add_active_gateway(&s, "p1");
            let mut conn = s.db().get().unwrap();
            for id in ["begun", "cancelled", "given-up"] {
                let publication = crate::fixtures::publication(id, "p1");
                publications::insert(&mut conn, &publication, &[crate::fixtures::part(1)], None)
                    .unwrap();
                let sealed = publications::Sealed {
                    enc_json: "{}",
                    key_commitment: None,
                    stored_sha256: "00",
                };
                publications::set_sealed(&conn, id, 0, 0, sealed).unwrap();
            }
            // The app was closed before their jobs could remove what they had written.
            publications::cancel(&conn, "cancelled").unwrap();
            publications::give_up(&conn, "given-up").unwrap();
            ["begun", "cancelled", "given-up"].map(|id| {
                let path = s.quarantine().path_for(id, 0, 0);
                std::fs::write(&path, b"sealed").unwrap();
                path
            })
        };
        let s = open();
        assert_eq!(paths.map(|path| path.exists()), [true, false, false]);
        let conn = s.db().get().unwrap();
        let left = publications::list(&conn).unwrap();
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].id, "begun");
    }
}
