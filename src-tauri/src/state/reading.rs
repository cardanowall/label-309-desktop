//! The two engines that read: the one that copies the feed of the active gateway, and the
//! one that looks in the copy for messages to the user's identities.
//!
//! The first reads only what is public and runs whether the vault is open or not. The
//! second needs the keys of the identities and runs only while it is.

use std::sync::{Arc, Mutex, MutexGuard};

use tauri_specta::Event as _;

use super::AppState;
use crate::board::Board;
use crate::db::feeds::Shown;
use crate::inbox::{InboxEngine, InboxScanStatusDto};
use crate::ipc::error::IpcError;
use crate::ipc::events::{RecordsChanged, SyncStatusChanged};
use crate::sync::engine::status_from_db;
use crate::sync::{SyncEngine, SyncStatusDto, SyncTarget};

/// The engines, and what they say.
pub(super) struct Reading {
    /// The engine that copies the feed. It is replaced when another gateway becomes the
    /// active one, and stopped when there is none or reading is off; a lock leaves it.
    sync: Mutex<Option<SyncEngine>>,
    /// What it says, or the last one did.
    sync_board: Arc<Board<SyncStatusDto>>,
    /// Lets one thing at a time decide whether it runs and for which gateway
    /// ([`AppState::reconcile_sync`]).
    sync_changes: Mutex<()>,
    /// What the window was last told about the records.
    announced: Mutex<Announced>,
    /// The engine that looks for messages.
    inbox: Mutex<Option<InboxEngine>>,
    /// What it says.
    inbox_board: Arc<Board<InboxScanStatusDto>>,
    /// Lets one thing at a time decide whether it runs: [`AppState::reconcile_inbox`], or
    /// a lock.
    inbox_changes: Mutex<()>,
}

impl Default for Reading {
    fn default() -> Self {
        Self {
            sync: Mutex::new(None),
            sync_board: Board::new(SyncStatusDto::idle(String::new())),
            sync_changes: Mutex::new(()),
            announced: Mutex::new(Announced::default()),
            inbox: Mutex::new(None),
            inbox_board: Board::new(InboxScanStatusDto::idle()),
            inbox_changes: Mutex::new(()),
        }
    }
}

impl Reading {
    /// Do `work` while nobody else decides about the engine that looks for messages.
    pub(super) fn while_inbox_stays<T>(&self, work: impl FnOnce() -> T) -> T {
        let _guard = self
            .inbox_changes
            .lock()
            .expect("inbox-changes Mutex poisoned");
        work()
    }
}

/// What the window was last told about the records.
#[derive(Debug, Default)]
struct Announced {
    /// The feed it shows.
    shown: Option<Shown>,
    /// Its records have changed since.
    is_behind: bool,
}

/// What to do about the engine that copies the feed.
#[derive(Debug, Clone, PartialEq, Eq)]
enum SyncReconcileAction {
    /// It is as it should be, and is not interrupted.
    None,
    /// None should run.
    Stop,
    /// One for this feed should run, and there is none or another one.
    Start(SyncTarget),
}

/// What to do so that the feed that is `running` becomes the `target`.
fn reconcile_action(
    target: Option<SyncTarget>,
    running: Option<SyncTarget>,
) -> SyncReconcileAction {
    match (target, running) {
        (Some(want), Some(have)) if want == have => SyncReconcileAction::None,
        (Some(want), _) => SyncReconcileAction::Start(want),
        (None, Some(_)) => SyncReconcileAction::Stop,
        (None, None) => SyncReconcileAction::None,
    }
}

impl AppState {
    // --- the copy of the feed -------------------------------------------------

    pub(super) fn sync_engine(&self) -> MutexGuard<'_, Option<SyncEngine>> {
        self.reading
            .sync
            .lock()
            .expect("sync-engine Mutex poisoned")
    }

    /// Whether the user wants the feed to be read. They do unless they say otherwise.
    #[must_use]
    pub fn sync_enabled(&self) -> bool {
        self.settings.sync_enabled()
    }

    /// Store whether the user wants the feed to be read. The caller also has to call
    /// [`reconcile_sync`](Self::reconcile_sync).
    ///
    /// # Errors
    ///
    /// The error of writing the settings.
    pub fn set_sync_enabled(&self, enabled: bool) -> std::io::Result<()> {
        self.settings.set_sync_enabled(enabled)
    }

    /// Read the feed of the active gateway if the user wants it, and otherwise none.
    /// Called after everything that may have changed one of these.
    ///
    /// What is wanted is looked up here and not taken from the caller, one call at a time,
    /// so the last of two calls leaves the engine as it should be, whatever each of them
    /// was about. An engine that reads the right feed already is not interrupted.
    ///
    /// **Lock order:** `sync_changes`, then the database, then `sync`.
    pub fn reconcile_sync<R: tauri::Runtime>(&self, app: &tauri::AppHandle<R>) {
        let _changes = self
            .reading
            .sync_changes
            .lock()
            .expect("sync-changes Mutex poisoned");

        let active = self.provider_manager().active().ok().flatten();
        let active_id = active.as_ref().map(|p| p.id.clone()).unwrap_or_default();
        let target = active.filter(|_| self.sync_enabled()).map(|p| SyncTarget {
            provider_id: p.id,
            base_url: p.base_url,
        });
        let is_wanted = target.is_some();
        match reconcile_action(target, self.sync_engine_target()) {
            SyncReconcileAction::None => {}
            SyncReconcileAction::Stop => self.stop_sync_engine(),
            SyncReconcileAction::Start(target) => {
                self.set_sync_engine(SyncEngine::new(target), app.clone());
            }
        }
        if !is_wanted {
            // Nobody else says what there is of the provider that is active now.
            let known = status_from_db(self, &active_id);
            self.reading.sync_board.take(known, |status| {
                let _ = SyncStatusChanged(status).emit(app);
            });
        }
        self.announce_records(app, false);
    }

    /// Start `engine` in the place of the one there is.
    fn set_sync_engine<R: tauri::Runtime>(&self, engine: SyncEngine, app: tauri::AppHandle<R>) {
        // Before the lock, which the window waits for when the user asks for a turn.
        let known = status_from_db(self, &engine.target().provider_id);
        let mut place = self.sync_engine();
        if let Some(old) = place.take() {
            old.stop();
        }
        let status = self.reading.sync_board.take(known, |status| {
            let _ = SyncStatusChanged(status).emit(&app);
        });
        engine.spawn(app, status);
        *place = Some(engine);
    }

    /// Stop reading the feed.
    pub fn stop_sync_engine(&self) {
        if let Some(engine) = self.sync_engine().take() {
            engine.stop();
        }
    }

    /// Which feed is being read, if one is.
    #[must_use]
    pub fn sync_engine_target(&self) -> Option<SyncTarget> {
        let engine = self.sync_engine();
        engine.as_ref().map(|engine| engine.target().clone())
    }

    /// Read the feed now and not only when it is time, if it is being read at all.
    pub fn trigger_sync(&self) {
        if let Some(engine) = self.sync_engine().as_ref() {
            engine.trigger();
        }
    }

    /// What is known about the reading of the active provider's feed.
    #[must_use]
    pub fn sync_status(&self) -> SyncStatusDto {
        self.reading.sync_board.status()
    }

    /// Tell the window that its lists of records are out of date, if they are: when the
    /// records of the feed have `changed`, or when another feed is shown now.
    ///
    /// If the database does not say what is shown, the next call tells of it.
    pub fn announce_records<R: tauri::Runtime>(&self, app: &tauri::AppHandle<R>, changed: bool) {
        let mut announced = self
            .reading
            .announced
            .lock()
            .expect("announced Mutex poisoned");
        announced.is_behind |= changed;
        let Some(shown) = self
            .db
            .get()
            .ok()
            .and_then(|conn| crate::provider::shown(&conn).ok())
        else {
            return;
        };
        // The first one is the feed the window begins with.
        let another_feed = announced.shown.is_some_and(|before| before != shown);
        announced.shown = Some(shown);
        if std::mem::take(&mut announced.is_behind) || another_feed {
            let _ = RecordsChanged { another_feed }.emit(app);
        }
    }

    // --- the search for messages ----------------------------------------------

    /// How many messages of every identity are neither read nor dismissed.
    ///
    /// # Errors
    ///
    /// An internal error when they cannot be counted.
    pub fn unread_count(&self) -> Result<u32, IpcError> {
        let conn = self.db.get().map_err(|_| IpcError::internal())?;
        let count = crate::provider::shown(&conn)
            .and_then(|shown| crate::db::inbox::unread_count(&conn, shown))
            .map_err(|_| IpcError::internal())?;
        Ok(u32::try_from(count.max(0)).unwrap_or(u32::MAX))
    }

    fn inbox_engine(&self) -> MutexGuard<'_, Option<InboxEngine>> {
        self.reading
            .inbox
            .lock()
            .expect("inbox-engine Mutex poisoned")
    }

    /// Look for messages if the vault is open, and otherwise not. Called after every
    /// change of the lock state. A search that is under way is not interrupted.
    pub fn reconcile_inbox<R: tauri::Runtime>(&self, app: &tauri::AppHandle<R>) {
        self.reading.while_inbox_stays(|| {
            if !self.is_unlocked() {
                self.stop_inbox_engine();
                return;
            }
            let mut place = self.inbox_engine();
            if place.is_none() {
                let engine = InboxEngine::new();
                let status = self
                    .reading
                    .inbox_board
                    .take(InboxScanStatusDto::idle(), |_| {});
                engine.spawn(app.clone(), status);
                *place = Some(engine);
            }
        });
    }

    /// Stop the search. The window learns of it with the lock state
    /// ([`AppState::announce_lock_state`]).
    pub fn stop_inbox_engine(&self) {
        let mut place = self.inbox_engine();
        if let Some(engine) = place.take() {
            engine.stop();
        }
        self.reading
            .inbox_board
            .take(InboxScanStatusDto::idle(), |_| {});
    }

    /// Whether messages are looked for.
    #[must_use]
    pub fn inbox_engine_running(&self) -> bool {
        self.inbox_engine().is_some()
    }

    /// Look for messages now and not only when it is time, if they are looked for at all:
    /// there is another identity, there are new records, or the user asks for it.
    pub fn wake_inbox(&self) {
        if let Some(engine) = self.inbox_engine().as_ref() {
            engine.trigger();
        }
    }

    /// How far the search for messages is. Idle while the vault is locked.
    #[must_use]
    pub fn inbox_status(&self) -> InboxScanStatusDto {
        self.reading.inbox_board.status()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::models::Provider;
    use crate::db::providers;
    use crate::state::testing::{add_active_gateway, app_state as state, app_with, sent_row};
    use tauri::Manager as _;

    #[test]
    fn reconcile_action_converges_to_the_authoritative_target() {
        let target = |provider_id: &str, base_url: &str| {
            Some(SyncTarget {
                provider_id: provider_id.to_string(),
                base_url: base_url.to_string(),
            })
        };
        let start = |target: Option<SyncTarget>| SyncReconcileAction::Start(target.unwrap());
        let (p1, p2) = (target("p1", "https://a"), target("p2", "https://a"));
        // The same provider at another address has another feed.
        let moved = target("p1", "https://b");
        assert_eq!(reconcile_action(p1.clone(), None), start(p1.clone()));
        assert_eq!(reconcile_action(p2.clone(), p1.clone()), start(p2));
        assert_eq!(reconcile_action(moved.clone(), p1.clone()), start(moved));
        // One that reads the right feed is not interrupted.
        assert_eq!(
            reconcile_action(p1.clone(), p1.clone()),
            SyncReconcileAction::None
        );
        assert_eq!(reconcile_action(None, p1), SyncReconcileAction::Stop);
        assert_eq!(reconcile_action(None, None), SyncReconcileAction::None);
    }

    #[test]
    fn reconcile_starts_an_engine_bound_to_the_active_provider() {
        let (_dir, s) = state();
        add_active_gateway(&s, "p1");
        s.set_sync_enabled(true).unwrap();
        let app = app_with(s);
        let s = app.state::<AppState>();

        assert!(
            s.sync_engine_target().is_none(),
            "no engine before reconcile"
        );
        s.reconcile_sync(app.handle());
        assert_eq!(
            s.sync_engine_target().map(|t| t.provider_id).as_deref(),
            Some("p1"),
            "reconcile binds the engine to the active provider"
        );
    }

    /// What the window is told of `E` while `work` runs.
    fn told<E: tauri_specta::Event + serde::de::DeserializeOwned + Send + 'static>(
        app: &tauri::App<tauri::test::MockRuntime>,
        work: impl FnOnce(),
    ) -> Vec<E> {
        let frames = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&frames);
        let id = E::listen(app.handle(), move |event| {
            sink.lock().unwrap().push(event.payload);
        });
        work();
        tauri::Listener::unlisten(app.handle(), id);
        let mut frames = frames.lock().unwrap();
        std::mem::take(&mut *frames)
    }

    #[test]
    fn the_window_is_told_what_there_is_of_the_provider_that_is_active_now() {
        let (_dir, s) = state();
        add_active_gateway(&s, "p1");
        // The address of the other one, and what was read from it before.
        let second = Provider {
            base_url: "https://second.example".to_string(),
            ..crate::fixtures::provider("p2", false)
        };
        providers::insert(&s.db().get().unwrap(), &second).unwrap();
        let page = [crate::fixtures::Fixture::open(b"a").row(&crate::fixtures::tx(1), 9)];
        let network = crate::network::DeploymentNetwork::Mainnet;
        crate::fixtures::take_from(s.db(), &second.base_url, network, &page);
        // Reading is off, so no engine says anything.
        s.set_sync_enabled(false).unwrap();
        let app = app_with(s);
        let s = app.state::<AppState>();
        s.reconcile_sync(app.handle());

        let same = told::<RecordsChanged>(&app, || s.reconcile_sync(app.handle()));
        assert!(same.is_empty(), "the lists are up to date");

        s.provider_manager().set_active("p2").unwrap();
        let frames = told::<SyncStatusChanged>(&app, || {
            let lists = told::<RecordsChanged>(&app, || s.reconcile_sync(app.handle()));
            assert_eq!(lists.len(), 1);
            assert!(lists[0].another_feed);
        });
        let last = &frames.last().unwrap().0;
        assert_eq!(
            (last.provider_id.as_str(), last.mirrored_count.as_str()),
            ("p2", "1")
        );
        assert_eq!(&s.sync_status(), last);
    }

    #[test]
    fn a_change_of_the_records_is_told_of_once_the_database_answers() {
        let (_dir, s) = state();
        add_active_gateway(&s, "p1");
        let app = app_with(s);
        let s = app.state::<AppState>();
        let rename = |from: &str, to: &str| {
            let conn = s.db().get().unwrap();
            conn.execute_batch(&format!("ALTER TABLE {from} RENAME TO {to}"))
                .unwrap();
        };
        let told_after = |changed: bool| {
            told::<RecordsChanged>(&app, || s.announce_records(app.handle(), changed)).len()
        };
        rename("provider", "away");
        assert_eq!(told_after(true), 0);
        rename("away", "provider");
        assert_eq!(told_after(false), 1);
        assert_eq!(told_after(false), 0);
    }

    #[test]
    fn a_publication_is_told_of_as_it_is_stored() {
        let (_dir, s) = state();
        add_active_gateway(&s, "p1");
        let conn = s.db().get().unwrap();
        crate::db::sent::insert(&conn, &sent_row("poe", "p1", "confirmed")).unwrap();
        drop(conn);
        let app = app_with(s);
        let s = app.state::<AppState>();
        let told = told::<crate::ipc::events::SentLifecycleChanged>(&app, || {
            crate::sent::announce(app.handle(), &s, "poe");
            crate::sent::announce(app.handle(), &s, "unknown");
        });
        let told: Vec<_> = told
            .iter()
            .map(|one| (&*one.poe_id, &*one.status))
            .collect();
        assert_eq!(told, [("poe", "confirmed")]);
    }

    #[test]
    fn that_a_record_has_failed_is_news_once() {
        let (_dir, s) = state();
        add_active_gateway(&s, "p1");
        let conn = s.db().get().unwrap();
        for (poe_id, status) in [
            ("lost", "failed"),
            ("other", "failed"),
            ("here", "confirmed"),
        ] {
            crate::db::sent::insert(&conn, &sent_row(poe_id, "p1", status)).unwrap();
        }
        drop(conn);
        let app = app_with(s);
        let s = app.state::<AppState>();
        let told = told::<crate::ipc::events::SentLifecycleChanged>(&app, || {
            for poe_id in ["lost", "lost", "here", "other"] {
                crate::sent::announce(app.handle(), &s, poe_id);
            }
        });
        let news: Vec<_> = told.iter().map(|one| one.has_just_failed).collect();
        assert_eq!(news, [true, false, false, true]);
    }

    #[test]
    fn reconcile_does_not_restart_an_already_correct_engine() {
        let (_dir, s) = state();
        add_active_gateway(&s, "p1");
        s.set_sync_enabled(true).unwrap();
        let app = app_with(s);
        let s = app.state::<AppState>();

        s.reconcile_sync(app.handle());
        let token_before = s.sync_engine().as_ref().unwrap().cancel_token();

        // A second reconcile with the same authoritative state must NOT restart the
        // engine (no interrupting an in-flight cycle): the live token is unchanged.
        s.reconcile_sync(app.handle());
        let token_after = s.sync_engine().as_ref().unwrap().cancel_token();
        assert!(
            !token_before.is_cancelled(),
            "the original engine was not stopped"
        );
        assert!(
            !token_after.is_cancelled(),
            "the still-correct engine keeps running"
        );
    }

    #[test]
    fn reconcile_stops_the_engine_when_sync_is_disabled() {
        let (_dir, s) = state();
        add_active_gateway(&s, "p1");
        s.set_sync_enabled(true).unwrap();
        let app = app_with(s);
        let s = app.state::<AppState>();

        s.reconcile_sync(app.handle());
        assert_eq!(
            s.sync_engine_target().map(|t| t.provider_id).as_deref(),
            Some("p1")
        );

        // Disable sync: reconcile must converge to no engine.
        s.set_sync_enabled(false).unwrap();
        s.reconcile_sync(app.handle());
        assert!(
            s.sync_engine_target().is_none(),
            "reconcile stops the engine when sync is disabled"
        );
    }

    #[test]
    fn reconcile_runtime_free_paths_need_no_app_spawn() {
        // The Stop and None convergences perform no spawn, so they are exercisable
        // through the mock app too and must leave no engine running.
        let (_dir, s) = state();
        // Sync enabled but NO active provider → target None → no engine.
        s.set_sync_enabled(true).unwrap();
        let app = app_with(s);
        let s = app.state::<AppState>();
        s.reconcile_sync(app.handle());
        assert!(
            s.sync_engine_target().is_none(),
            "no active provider → no engine"
        );
    }
}
