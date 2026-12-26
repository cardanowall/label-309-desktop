//! How the records in Sent are followed until they are final.
//!
//! Each has a tracker, a stream from the gateway it was sent to, as far as there is room;
//! the others wait for a place. Those that are on the chain already, or that wait, are also
//! asked about from time to time, so that they get on without a stream of their own. Both
//! need the key of the gateway, so nothing is followed while the vault is locked. What is in Sent says what
//! there is to follow, so nothing is lost with that:
//! [`AppState::reconcile_lifecycle_trackers`] starts from there again.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Mutex, MutexGuard};

use tauri::Manager as _;

use super::AppState;
use crate::sent::tracker::{new_tracker, SentTracker, TrackerSpawn};
use crate::worker::CancellationToken;

/// How many records have a tracker at a time. Each is a connection and a thread.
pub const MAX_LIFECYCLE_TRACKERS: usize = 8;

/// How many records are asked about at a time.
pub const MAX_LIFECYCLE_POLLS: usize = 8;

/// How many confirmed records are asked about at a time. Nobody waits for an answer.
const MAX_CONFIRMED_POLLS: usize = 2;

/// What is being followed.
#[derive(Default)]
pub(super) struct Tracking {
    trackers: Mutex<LifecycleRegistry>,
    polls: Mutex<Polls>,
    /// The confirmed records that are asked about once more.
    confirmed: Mutex<Polls>,
}

/// A record that a gateway is to be asked about.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Due {
    poe_id: String,
    provider_id: String,
    /// The transaction it is in, as far as it is known here.
    tx_hash: Option<String>,
}

/// What a gateway is asked about a record.
#[derive(Debug, Clone, Copy)]
enum Question {
    /// How far one is that is on its way.
    HowFar,
    /// Whether one that was confirmed still is.
    IsItThere,
}

/// waiting first. There are never more than [`MAX_LIFECYCLE_TRACKERS`].
///
/// A tracker is here before its reader is started, and so before that can end. Whoever
/// takes it from here also stops its reader, started or not.
#[derive(Default)]
struct LifecycleRegistry {
    /// By `poe_id`.
    active: HashMap<String, SentTracker>,
    /// The `poe_id`s, each of them once.
    waiting: VecDeque<String>,
}

/// A place in the registry that a reader is to be started for.
struct ReservedTracker {
    poe_id: String,
    reader_id: u64,
    cancel: CancellationToken,
}

impl LifecycleRegistry {
    /// Whether the record has a tracker, or waits for one.
    fn knows(&self, poe_id: &str) -> bool {
        self.active.contains_key(poe_id) || self.waiting.iter().any(|id| id == poe_id)
    }

    /// Give the record a tracker, or put it last in the queue when there is no place.
    fn reserve(&mut self, poe_id: &str) -> Option<ReservedTracker> {
        if self.active.len() >= MAX_LIFECYCLE_TRACKERS {
            self.waiting.push_back(poe_id.to_string());
            return None;
        }
        let tracker = new_tracker(poe_id.to_string());
        let reserved = ReservedTracker {
            poe_id: poe_id.to_string(),
            reader_id: tracker.reader_id(),
            cancel: tracker.cancel_token(),
        };
        self.active.insert(poe_id.to_string(), tracker);
        Some(reserved)
    }

    /// Give the free places to those that wait.
    fn reserve_free_slots(&mut self) -> Vec<ReservedTracker> {
        let free = MAX_LIFECYCLE_TRACKERS.saturating_sub(self.active.len());
        let next: Vec<String> = self.waiting.drain(..free.min(self.waiting.len())).collect();
        next.iter()
            .filter_map(|poe_id| self.reserve(poe_id))
            .collect()
    }

    /// Take out the tracker that `reader_id` belongs to. Another one can be in its place
    /// by now, and stays.
    fn release(&mut self, poe_id: &str, reader_id: u64) -> bool {
        let is_its_place = self
            .active
            .get(poe_id)
            .is_some_and(|tracker| tracker.reader_id() == reader_id);
        is_its_place && self.active.remove(poe_id).is_some()
    }
}

/// The records that are asked about from time to time, by `poe_id`.
#[derive(Default)]
struct Polls {
    running: HashSet<String>,
    /// All that are due, the next one first. One that was begun is the last from then on,
    /// and one that is new comes behind those that wait already. So each of them has its
    /// turn, however many come or do not get on.
    queue: VecDeque<String>,
}

impl Polls {
    /// Of those that are `due`, begin as many as there is room for and return them. There are
    /// never more than `most` at a time.
    fn begin(&mut self, due: Vec<Due>, most: usize) -> Vec<Due> {
        let order: Vec<String> = due.iter().map(|one| one.poe_id.clone()).collect();
        let mut due: HashMap<String, Due> = due
            .into_iter()
            .map(|one| (one.poe_id.clone(), one))
            .collect();
        self.queue.retain(|poe_id| due.contains_key(poe_id));
        for poe_id in order {
            if !self.queue.contains(&poe_id) {
                self.queue.push_back(poe_id);
            }
        }
        let room = most.saturating_sub(self.running.len());
        let begun: Vec<Due> = self
            .queue
            .iter()
            .filter(|poe_id| !self.running.contains(*poe_id))
            .take(room)
            .filter_map(|poe_id| due.remove(poe_id))
            .collect();
        for one in &begun {
            self.queue.retain(|poe_id| *poe_id != one.poe_id);
            self.queue.push_back(one.poe_id.clone());
            self.running.insert(one.poe_id.clone());
        }
        begun
    }
}

impl AppState {
    /// How many records have a tracker.
    #[must_use]
    pub fn lifecycle_tracker_count(&self) -> usize {
        self.trackers().active.len()
    }

    /// Whether the record has a tracker.
    #[must_use]
    pub fn has_lifecycle_tracker(&self, poe_id: &str) -> bool {
        self.trackers().active.contains_key(poe_id)
    }

    /// How many records are being asked about.
    #[must_use]
    pub fn lifecycle_poll_count(&self) -> usize {
        self.polls(Question::HowFar).running.len()
    }

    fn trackers(&self) -> MutexGuard<'_, LifecycleRegistry> {
        self.tracking
            .trackers
            .lock()
            .expect("lifecycle-trackers Mutex poisoned")
    }

    fn polls(&self, question: Question) -> MutexGuard<'_, Polls> {
        let polls = match question {
            Question::HowFar => &self.tracking.polls,
            Question::IsItThere => &self.tracking.confirmed,
        };
        polls.lock().expect("lifecycle-polls Mutex poisoned")
    }

    /// Follow every record in Sent that is not final yet, the oldest first.
    ///
    /// This is also what makes up for a record whose publication was stored and then not
    /// followed, because the app was closed. Without the key of a gateway nothing of it
    /// happens, so a call while the vault is locked, or that a lock overtakes, does
    /// nothing; see [`while_open_since`](Self::while_open_since).
    pub fn reconcile_lifecycle_trackers<R: tauri::Runtime>(&self, app: &tauri::AppHandle<R>) {
        let generation = self.unlock_generation();
        let rows = {
            let Ok(conn) = self.db.get() else { return };
            match crate::db::sent::list_non_terminal(&conn) {
                Ok(rows) => rows,
                Err(_) => return,
            }
        };
        for row in &rows {
            self.ensure_lifecycle_tracker(&row.poe_id, app);
        }

        let mut due = Vec::new();
        for row in rows {
            let Some(provider_id) = row.provider_id else {
                continue;
            };
            // Its own stream says everything of one without a transaction.
            if row.tx_hash.is_some() || !self.has_lifecycle_tracker(&row.poe_id) {
                due.push(Due {
                    poe_id: row.poe_id,
                    provider_id,
                    tx_hash: row.tx_hash,
                });
            }
        }
        self.ask_about_those(due, Question::HowFar, generation, app);
    }

    /// Ask about the records whose confirmation the chain can still take back. One that is
    /// taken back is followed again from the next
    /// [`reconcile_lifecycle_trackers`](Self::reconcile_lifecycle_trackers) on. Like that
    /// one it does nothing while the vault is locked.
    pub fn look_after_confirmed<R: tauri::Runtime>(&self, app: &tauri::AppHandle<R>) {
        let generation = self.unlock_generation();
        let Ok(conn) = self.db.get() else { return };
        let Ok(rows) = crate::db::sent::list_unsettled(&conn) else {
            return;
        };
        drop(conn);
        let due = rows.into_iter().map(|row| Due {
            poe_id: row.poe_id,
            provider_id: row.provider_id,
            tx_hash: Some(row.tx_hash),
        });
        self.ask_about_those(due.collect(), Question::IsItThere, generation, app);
    }

    /// Ask about as many of those that are `due` as there is room for.
    fn ask_about_those<R: tauri::Runtime>(
        &self,
        due: Vec<Due>,
        question: Question,
        generation: u64,
        app: &tauri::AppHandle<R>,
    ) {
        let cancel = self.asking_token();
        let most = match question {
            Question::HowFar => MAX_LIFECYCLE_POLLS,
            Question::IsItThere => MAX_CONFIRMED_POLLS,
        };
        if !self.is_open_since(generation) {
            return;
        }
        let begun = self.polls(question).begin(due, most);
        for one in begun {
            self.ask_about(one, question, generation, cancel.clone(), app);
        }
    }

    /// Ask the gateway how the record stands, on a thread of the pool, and store what it
    /// says. If it says nothing, a later turn asks again.
    fn ask_about<R: tauri::Runtime>(
        &self,
        one: Due,
        question: Question,
        generation: u64,
        cancel: CancellationToken,
        app: &tauri::AppHandle<R>,
    ) {
        let worker = self.worker.clone();
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            let poe_id = one.poe_id.clone();
            let job_app = app.clone();
            let job_cancel = cancel.clone();
            let _ = worker
                .run(cancel, move |_ctx| {
                    let state = job_app.state::<AppState>();
                    let gateway = state.while_open_since(generation, || {
                        let gateways = state.provider_manager();
                        let row = gateways.get_row(&one.provider_id).ok()?;
                        let key = gateways.resolve_key(&row).ok()?;
                        Some((row.base_url, key.map(|key| key.to_string())))
                    });
                    let Some(Some((base_url, key))) = gateway else {
                        return;
                    };
                    let (db, poe_id) = (state.db(), &one.poe_id);
                    let asked = match (question, &one.tx_hash) {
                        (_, None) => Ok(crate::sent::ask_about_waiting(
                            &base_url,
                            key,
                            db,
                            poe_id,
                            &job_cancel,
                        )),
                        (Question::HowFar, Some(tx_hash)) => crate::sent::poll_tx_once(
                            &base_url,
                            key,
                            db,
                            poe_id,
                            tx_hash,
                            &job_cancel,
                        ),
                        (Question::IsItThere, Some(tx_hash)) => crate::sent::ask_about_confirmed(
                            &base_url,
                            key,
                            db,
                            poe_id,
                            tx_hash,
                            &job_cancel,
                        ),
                    };
                    // What could not be stored is asked again.
                    if asked.unwrap_or(false) {
                        crate::sent::announce(&job_app, &state, poe_id);
                    }
                })
                .await;
            let state = app.state::<AppState>();
            state.polls(question).running.remove(&poe_id);
        });
    }

    /// Give the record a tracker, or a place in the queue for one, unless it has either
    /// already. One that is final, or whose gateway or key is gone, gets none.
    ///
    /// The registry is not locked while a reader is started, for that may wait for the
    /// keychain.
    pub fn ensure_lifecycle_tracker<R: tauri::Runtime>(
        &self,
        poe_id: &str,
        app: &tauri::AppHandle<R>,
    ) {
        let reserved = {
            let mut registry = self.trackers();
            if registry.knows(poe_id) {
                return;
            }
            registry.reserve(poe_id)
        };
        self.start_readers(reserved.into_iter().collect(), app);
    }

    /// Start the readers of these trackers. Where one cannot be started, its place goes to
    /// the next record that waits.
    fn start_readers<R: tauri::Runtime>(
        &self,
        mut reserved: Vec<ReservedTracker>,
        app: &tauri::AppHandle<R>,
    ) {
        while let Some(place) = reserved.pop() {
            if self.start_reader(&place, app).is_none() {
                let mut registry = self.trackers();
                if registry.release(&place.poe_id, place.reader_id) {
                    reserved.extend(registry.reserve_free_slots());
                }
            }
        }
    }

    /// Start the reader of a tracker, or return `None` if there is nothing to follow or no
    /// key to follow it with. Every start comes through here, also one that follows on the
    /// end of another reader and so may come after a lock.
    fn start_reader<R: tauri::Runtime>(
        &self,
        place: &ReservedTracker,
        app: &tauri::AppHandle<R>,
    ) -> Option<()> {
        let conn = self.db.get().ok()?;
        let row = crate::db::sent::get(&conn, &place.poe_id).ok()??;
        drop(conn);
        if crate::db::sent::TERMINAL_STATUSES.contains(&row.status.as_str()) {
            return None;
        }
        // Not the active gateway: the record is known to the one it was sent to.
        let gateway = self.provider_manager().get_row(&row.provider_id?).ok()?;
        let api_key = self.while_open_since(self.unlock_generation(), || {
            self.provider_manager().resolve_key(&gateway).ok()?
        })??;

        crate::sent::tracker::spawn_reader(
            place.cancel.clone(),
            TrackerSpawn {
                base_url: gateway.base_url,
                api_key,
                poe_id: place.poe_id.clone(),
                reader_id: place.reader_id,
                db: self.db.clone(),
                app: app.clone(),
            },
        );
        Some(())
    }

    /// Stop following the record, and give its place to the next one that waits.
    pub fn stop_lifecycle_tracker<R: tauri::Runtime>(
        &self,
        poe_id: &str,
        app: &tauri::AppHandle<R>,
    ) {
        let reserved = {
            let mut registry = self.trackers();
            registry.active.remove(poe_id);
            registry.reserve_free_slots()
        };
        self.start_readers(reserved, app);
    }

    /// Give up the place of a reader that has ended, for the next one that waits. It says
    /// which reader it was: the record may have been given another one meanwhile, and that
    /// one stays.
    pub fn release_lifecycle_slot<R: tauri::Runtime>(
        &self,
        poe_id: &str,
        reader_id: u64,
        app: &tauri::AppHandle<R>,
    ) {
        let reserved = {
            let mut registry = self.trackers();
            if !registry.release(poe_id, reader_id) {
                return;
            }
            registry.reserve_free_slots()
        };
        self.start_readers(reserved, app);
    }

    /// Stop every tracker, for each has a key, and forget who waits for one.
    pub(super) fn stop_all_lifecycle_trackers(&self) {
        *self.trackers() = LifecycleRegistry::default();
    }

    /// Stop the trackers of records that were sent to this gateway, because its key is
    /// changed or goes away and each has a copy of it. Those that wait have none and keep
    /// their place. The next [`reconcile_lifecycle_trackers`](Self::reconcile_lifecycle_trackers)
    /// starts the stopped ones again, with the key there is then.
    pub fn stop_lifecycle_trackers_for_provider(&self, provider_id: &str) {
        let followed: Vec<String> = self.trackers().active.keys().cloned().collect();
        let Ok(conn) = self.db.get() else { return };
        let is_sent_there = |poe_id: &String| {
            crate::db::sent::went_through(&conn, poe_id, provider_id).unwrap_or(true)
        };
        let to_stop: Vec<String> = followed.into_iter().filter(is_sent_there).collect();
        let mut registry = self.trackers();
        for poe_id in &to_stop {
            registry.active.remove(poe_id);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::state::testing::{
        add_active_gateway, app_state as state, app_state_with_keychain, app_with, sent_row,
        unlocked_session, CountingKeychain,
    };
    use crate::vault::keychain::MockKeychain;

    /// The one at another address knows nothing of the record, and is told nothing about it.
    #[test]
    fn a_record_is_asked_about_only_at_the_gateway_it_was_sent_to() {
        let (_dir, s) = state();
        let gateways = s.provider_manager();
        let id = gateways
            .add("A".into(), "https://a.example/v1".into())
            .unwrap()
            .id;
        gateways.set_key(&id, b"key").unwrap();
        let conn = s.db().get().unwrap();
        for (poe_id, status) in [("on-its-way", "confirming"), ("there", "confirmed")] {
            let row = crate::db::models::SentRow {
                tx_hash: Some("aa".repeat(32)),
                ..sent_row(poe_id, &id, status)
            };
            crate::db::sent::insert(&conn, &row).unwrap();
        }
        let asked = || {
            let on_their_way = crate::db::sent::list_non_terminal(&conn).unwrap();
            let on_their_way = on_their_way.iter().filter(|row| row.provider_id.is_some());
            let confirmed = crate::db::sent::list_unsettled(&conn).unwrap();
            (on_their_way.count(), confirmed.len())
        };
        assert_eq!(asked(), (1, 1));
        let move_to = |url: &str| gateways.update(&id, "A".into(), url.into()).unwrap();
        // The same server.
        move_to("https://a.example/v2");
        assert_eq!(asked(), (1, 1));
        move_to("https://b.example/v2");
        gateways.set_key(&id, b"key").unwrap();
        assert_eq!(asked(), (0, 0));
        // It is back.
        move_to("https://a.example/v2");
        gateways.set_key(&id, b"key").unwrap();
        assert_eq!(asked(), (1, 1));
    }

    #[test]
    fn ensure_tracker_skips_a_terminal_row_and_a_keyless_provider() {
        // A keyless provider has no reachable SSE stream, and a terminal row needs
        // no tracker — neither installs one, and the registry stays empty (so a
        // keyless/terminal publish never spins a doomed reader).
        let (_dir, s) = state();
        add_active_gateway(&s, "p1"); // inserted keyless (api_key_ref = None)
        {
            let conn = s.db().get().unwrap();
            crate::db::sent::insert(&conn, &sent_row("poe_live", "p1", "submitting")).unwrap();
            crate::db::sent::insert(&conn, &sent_row("poe_done", "p1", "confirmed")).unwrap();
        }
        let app = app_with(s);
        let s = app.state::<AppState>();
        // Unlock first: the start now resolves the provider key under the lock-state
        // lease, so this exercises the keyless/terminal SKIP (not the lock gate — that
        // is `reconcile_starts_no_tracker_while_locked`).
        let session = unlocked_session(&s);
        s.try_install_session(session, s.unlock_generation());
        assert!(s.is_unlocked());

        s.ensure_lifecycle_tracker("poe_live", app.handle());
        s.ensure_lifecycle_tracker("poe_done", app.handle());
        assert_eq!(
            s.lifecycle_tracker_count(),
            0,
            "no tracker for a keyless provider or a terminal row"
        );
    }

    #[test]
    fn lifecycle_registry_knows_active_and_queued_ids() {
        // The dedup membership check that keeps the registry from ever starting two
        // readers for one record: a `poe_id` already queued (or active) is "known".
        let mut reg = LifecycleRegistry::default();
        reg.waiting.push_back("poe_a".to_string());
        assert!(reg.knows("poe_a"), "a queued id is known");
        assert!(!reg.knows("poe_b"), "an unseen id is not known");
    }

    #[test]
    fn a_freed_slot_promotes_a_queued_tracker_when_at_capacity() {
        // The slot-leak fix, exercised at the registry level: with the live set at
        // MAX_LIFECYCLE_TRACKERS and one more record queued, freeing one slot (as a
        // reader does when its loop ends on a terminal frame) must promote the queued
        // `poe_id` into an active tracker — so the cap can never wedge new records out
        // forever. A keyed provider (with an unreachable URL) is used so each
        // `ensure_lifecycle_tracker` actually installs a live handle; the reader
        // threads loop on the connection failure and never self-exit, so the
        // promotion is driven solely by the explicit `stop_lifecycle_tracker` here.
        let (_dir, s) = state();
        add_active_gateway(&s, "p1");
        // Make the provider keyed so `start_reader` resolves a key and installs.
        s.provider_manager().set_key("p1", b"test-key").unwrap();
        // Seed MAX + 1 non-terminal Sent rows on that provider.
        let total = MAX_LIFECYCLE_TRACKERS + 1;
        {
            let conn = s.db().get().unwrap();
            for i in 0..total {
                crate::db::sent::insert(&conn, &sent_row(&format!("poe_{i}"), "p1", "submitting"))
                    .unwrap();
            }
        }
        let app = app_with(s);
        let s = app.state::<AppState>();
        // Unlock first: `start_reader` resolves the provider key under the
        // lock-state lease, so a tracker only installs while unlocked.
        let session = unlocked_session(&s);
        s.try_install_session(session, s.unlock_generation());
        assert!(s.is_unlocked());

        // Fill the registry: the first MAX become active, the last one queues.
        for i in 0..total {
            s.ensure_lifecycle_tracker(&format!("poe_{i}"), app.handle());
        }
        assert_eq!(
            s.lifecycle_tracker_count(),
            MAX_LIFECYCLE_TRACKERS,
            "the live set is capped"
        );
        let queued_id = format!("poe_{}", total - 1);
        assert!(
            !s.has_lifecycle_tracker(&queued_id),
            "the overflow record is queued, not active"
        );

        // Free one active slot (as a terminal reader does): the queued record is
        // promoted into the freed slot, and the live set stays at the cap.
        s.stop_lifecycle_tracker("poe_0", app.handle());
        assert!(
            !s.has_lifecycle_tracker("poe_0"),
            "the stopped tracker's slot is freed"
        );
        assert!(
            s.has_lifecycle_tracker(&queued_id),
            "a freed slot promotes the queued record into an active tracker"
        );
        assert_eq!(
            s.lifecycle_tracker_count(),
            MAX_LIFECYCLE_TRACKERS,
            "the promoted record refills the freed slot"
        );

        // Tear every reader down so no background thread outlives the test.
        s.stop_all_lifecycle_trackers();
    }

    #[test]
    fn no_provider_key_resolve_while_locked_at_startup() {
        // The lifecycle reconcile and the question what became of a record resolve the
        // provider key from the keychain, so they are KEYED operations. On a locked
        // cold boot they must run ZERO of them — the startup calls are deferred to
        // the post-unlock convergence and the periodic loop gates on the unlocked
        // session. This pins that invariant: with a keyed provider and a non-terminal
        // Sent row present, the guarded periodic-reconcile path makes no provider-key
        // keychain read while locked, then does once unlocked.
        let reads = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let (_dir, s) = app_state_with_keychain(Arc::new(CountingKeychain {
            inner: MockKeychain::new(),
            reads: std::sync::Arc::clone(&reads),
        }));
        // A keyed provider with a non-terminal Sent row — the row a startup reconcile
        // would otherwise resolve the key for.
        add_active_gateway(&s, "p1");
        s.provider_manager().set_key("p1", b"acct-bearer").unwrap();
        {
            let conn = s.db().get().unwrap();
            crate::db::sent::insert(&conn, &sent_row("poe_live", "p1", "submitting")).unwrap();
        }
        // The `set_key` above resolved nothing through `get_secret` (it WRITES), and
        // any read it performed is irrelevant — reset the counter to measure only the
        // reconcile path under test.
        reads.store(0, std::sync::atomic::Ordering::SeqCst);

        let app = app_with(s);
        let s = app.state::<AppState>();
        assert!(!s.is_unlocked(), "the app boots locked");

        // The periodic loop's guarded body: KEYED reconciles run ONLY while unlocked.
        // While locked, the guard skips them — zero provider-key reads.
        if s.is_unlocked() {
            crate::publish::control::ask_about_all(app.handle(), &s, true);
            s.reconcile_lifecycle_trackers(app.handle());
        }
        assert_eq!(
            reads.load(std::sync::atomic::Ordering::SeqCst),
            0,
            "no provider-key keychain read may happen while locked at startup"
        );

        // Unlock, then run the same keyed reconcile: now it resolves the key (proving
        // the operation IS keyed and the gate is what suppressed it while locked).
        let session = unlocked_session(&s);
        s.try_install_session(session, s.unlock_generation());
        assert!(s.is_unlocked());
        s.reconcile_lifecycle_trackers(app.handle());
        assert!(
            reads.load(std::sync::atomic::Ordering::SeqCst) >= 1,
            "an unlocked lifecycle reconcile resolves the provider key (it is keyed)"
        );
    }

    #[test]
    fn a_provider_key_mutation_stops_and_restarts_that_providers_trackers() {
        // A live tracker holds a copy of the provider key; on a key mutation the
        // tracker must be STOPPED (so it cannot keep authenticating with the stale
        // key) and the reconcile then RESTARTS it on the freshly resolved key. We
        // model the rotation's tracker handling: stop-for-provider tears the live
        // tracker down, and the follow-up reconcile re-installs it.
        let (_dir, s) = state();
        add_active_gateway(&s, "p1");
        s.provider_manager().set_key("p1", b"key-1").unwrap();
        {
            let conn = s.db().get().unwrap();
            // An unreachable URL means the reader thread loops on the connection
            // failure and never self-exits, so the tracker stays live for the assert.
            crate::db::sent::insert(&conn, &sent_row("poe_live", "p1", "submitting")).unwrap();
        }
        let app = app_with(s);
        let s = app.state::<AppState>();
        // The reconcile is keyed and unlocked-only (it resolves the provider key),
        // so unlock before exercising the tracker start/restart.
        let session = unlocked_session(&s);
        s.try_install_session(session, s.unlock_generation());
        assert!(s.is_unlocked());

        // Start the tracker (the post-unlock / set-key reconcile path).
        s.reconcile_lifecycle_trackers(app.handle());
        assert!(
            s.has_lifecycle_tracker("poe_live"),
            "a non-terminal keyed row starts a tracker"
        );

        // A key mutation stops THIS provider's live trackers.
        s.stop_lifecycle_trackers_for_provider("p1");
        assert!(
            !s.has_lifecycle_tracker("poe_live"),
            "a key mutation must stop the provider's live trackers (stale key)"
        );

        // The reconcile that follows the mutation restarts it on the new key.
        s.provider_manager().set_key("p1", b"key-2").unwrap();
        s.reconcile_lifecycle_trackers(app.handle());
        assert!(
            s.has_lifecycle_tracker("poe_live"),
            "the post-mutation reconcile restarts the tracker on the fresh key"
        );

        // A stop scoped to a DIFFERENT provider leaves this one's tracker alone.
        s.stop_lifecycle_trackers_for_provider("p2");
        assert!(
            s.has_lifecycle_tracker("poe_live"),
            "stopping another provider's trackers must not touch this one"
        );
    }

    #[test]
    fn a_stale_reader_release_cannot_evict_a_reinstalled_tracker() {
        // The registry keys trackers by poe_id, so a teardown + reconcile can
        // replace a record's handle while the OLD reader thread is still
        // draining. The old reader's slot-free quotes its reader_id; a release
        // whose id no longer matches the installed handle must be a no-op, or a
        // stale reader would tear down its freshly installed successor.
        let (_dir, s) = state();
        add_active_gateway(&s, "p1");
        s.provider_manager().set_key("p1", b"key-1").unwrap();
        {
            let conn = s.db().get().unwrap();
            crate::db::sent::insert(&conn, &sent_row("poe_live", "p1", "submitting")).unwrap();
        }
        let app = app_with(s);
        let s = app.state::<AppState>();
        // The reconcile is keyed and unlocked-only, so unlock before it can install
        // the tracker under test.
        let session = unlocked_session(&s);
        s.try_install_session(session, s.unlock_generation());
        s.reconcile_lifecycle_trackers(app.handle());
        let installed_id = {
            let reg = s.trackers();
            reg.active
                .get("poe_live")
                .expect("tracker installed")
                .reader_id()
        };

        // A stale reader (any other identity) releasing the key is a no-op.
        s.release_lifecycle_slot("poe_live", installed_id + 1, app.handle());
        assert!(
            s.has_lifecycle_tracker("poe_live"),
            "a release with a stale reader id must not evict the installed tracker"
        );

        // The owning reader's release frees the slot.
        s.release_lifecycle_slot("poe_live", installed_id, app.handle());
        assert!(
            !s.has_lifecycle_tracker("poe_live"),
            "the owning reader's release frees its slot"
        );
    }

    #[test]
    fn a_reader_that_ends_at_once_leaves_its_place() {
        let (_dir, s) = state();
        let gateway = crate::db::models::Provider {
            base_url: crate::fixtures::answering(403, "{}".to_string()),
            ..crate::fixtures::provider("p1", true)
        };
        {
            let conn = s.db().get().unwrap();
            crate::db::providers::insert(&conn, &gateway).unwrap();
            for number in 0..3 * MAX_LIFECYCLE_TRACKERS {
                let row = sent_row(&format!("poe_{number}"), "p1", "submitting");
                crate::db::sent::insert(&conn, &row).unwrap();
            }
        }
        s.provider_manager().set_key("p1", b"key").unwrap();
        let app = app_with(s);
        let s = app.state::<AppState>();
        let session = unlocked_session(&s);
        s.try_install_session(session, s.unlock_generation());
        // Each is refused, and gives its place to the next.
        s.reconcile_lifecycle_trackers(app.handle());
        let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
        let is_idle = || {
            let registry = s.trackers();
            registry.active.is_empty() && registry.waiting.is_empty()
        };
        while !is_idle() {
            assert!(
                std::time::Instant::now() < until,
                "a place is taken for ever"
            );
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    /// A gateway that says of every record that it is on its way, in the transaction
    /// `second`. It answers with the stream of the record, which stays open or not.
    fn gateway_with_streams(stay_open: bool) -> String {
        use std::io::{BufRead as _, Write as _};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            let mut open = Vec::new();
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut lines = std::io::BufReader::new(stream.try_clone().unwrap()).lines();
                while lines
                    .next()
                    .is_some_and(|line| line.is_ok_and(|line| !line.is_empty()))
                {}
                let _ = stream.write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\
                      Connection: close\r\n\r\nevent: state\n\
                      data: {\"status\":\"confirming\",\"tx_hash\":\"second\"}\n\n",
                );
                if stay_open {
                    open.push(stream);
                }
            }
        });
        address
    }

    #[test]
    fn a_record_that_the_chain_has_dropped_is_on_its_way_again() {
        let (_dir, s) = state();
        let gateway = crate::db::models::Provider {
            base_url: gateway_with_streams(false),
            ..crate::fixtures::provider("p1", true)
        };
        let now = crate::clock::now_unix();
        {
            let conn = s.db().get().unwrap();
            crate::db::providers::insert(&conn, &gateway).unwrap();
            for number in 0..2 * MAX_CONFIRMED_POLLS {
                let row = crate::db::models::SentRow {
                    tx_hash: Some("first".to_string()),
                    confirmed_at: Some(now - 60),
                    ..sent_row(&format!("poe_{number}"), "p1", "confirmed")
                };
                crate::db::sent::insert(&conn, &row).unwrap();
            }
        }
        s.provider_manager().set_key("p1", b"key").unwrap();
        let app = app_with(s);
        let s = app.state::<AppState>();
        let left = || {
            let conn = s.db().get().unwrap();
            crate::db::sent::list_unsettled(&conn).unwrap().len()
        };
        // Without the key of the gateway nobody can ask.
        s.look_after_confirmed(app.handle());
        assert!(s.polls(Question::IsItThere).running.is_empty());

        let session = unlocked_session(&s);
        s.try_install_session(session, s.unlock_generation());
        let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while left() > 0 {
            assert!(std::time::Instant::now() < until, "{} left", left());
            s.look_after_confirmed(app.handle());
            assert!(s.polls(Question::IsItThere).running.len() <= MAX_CONFIRMED_POLLS);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let conn = s.db().get().unwrap();
        let on_their_way = crate::db::sent::list_non_terminal(&conn).unwrap();
        assert_eq!(on_their_way.len(), 2 * MAX_CONFIRMED_POLLS);
        for row in on_their_way {
            assert_eq!(row.tx_hash.as_deref(), Some("second"));
        }
    }

    #[test]
    fn a_record_that_gets_no_stream_learns_its_transaction_all_the_same() {
        let (_dir, s) = state();
        let gateway = crate::db::models::Provider {
            base_url: gateway_with_streams(true),
            ..crate::fixtures::provider("p1", true)
        };
        {
            let conn = s.db().get().unwrap();
            crate::db::providers::insert(&conn, &gateway).unwrap();
            for number in 0..MAX_LIFECYCLE_TRACKERS + 2 {
                let row = sent_row(&format!("poe_{number}"), "p1", "submitting");
                crate::db::sent::insert(&conn, &row).unwrap();
            }
        }
        s.provider_manager().set_key("p1", b"key").unwrap();
        let app = app_with(s);
        let s = app.state::<AppState>();
        let session = unlocked_session(&s);
        s.try_install_session(session, s.unlock_generation());
        let unknown = || {
            let conn = s.db().get().unwrap();
            let rows = crate::db::sent::list_non_terminal(&conn).unwrap();
            rows.iter().filter(|row| row.tx_hash.is_none()).count()
        };
        let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while unknown() > 0 {
            assert!(std::time::Instant::now() < until, "{} left", unknown());
            s.reconcile_lifecycle_trackers(app.handle());
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        // None of the streams has ended.
        assert_eq!(s.lifecycle_tracker_count(), MAX_LIFECYCLE_TRACKERS);
        s.stop_all_lifecycle_trackers();
    }

    #[test]
    fn reconcile_starts_no_tracker_while_locked() {
        // The lifecycle reconcile is keyed and unlocked-only: called directly while
        // LOCKED it must refuse — no tracker started, no poll spawned — even with a
        // non-terminal keyed row present (the same row starts a tracker once
        // unlocked; see `a_provider_key_mutation_...`). This pins the gate fix so a
        // lock racing a reconcile can never resolve a provider key for a locked
        // session.
        let (_dir, s) = state();
        add_active_gateway(&s, "p1");
        s.provider_manager().set_key("p1", b"key-1").unwrap();
        {
            let conn = s.db().get().unwrap();
            crate::db::sent::insert(&conn, &sent_row("poe_live", "p1", "submitting")).unwrap();
        }
        let app = app_with(s);
        let s = app.state::<AppState>();
        assert!(!s.is_unlocked(), "the app boots locked");

        s.reconcile_lifecycle_trackers(app.handle());
        assert!(
            !s.has_lifecycle_tracker("poe_live"),
            "a locked reconcile must not start a tracker (it would resolve a provider key)"
        );
        assert_eq!(
            s.lifecycle_poll_count(),
            0,
            "and it spawns no tx-hash polls while locked"
        );
    }

    #[test]
    fn each_record_on_the_chain_has_its_turn_to_be_asked_about() {
        let due: Vec<Due> = (0..2 * MAX_LIFECYCLE_POLLS + 1)
            .map(|number| Due {
                poe_id: format!("poe_{number}"),
                provider_id: "p1".to_string(),
                tx_hash: Some("00".to_string()),
            })
            .collect();
        let mut polls = Polls::default();
        assert_eq!(
            polls.begin(due.clone(), MAX_LIFECYCLE_POLLS),
            due[..MAX_LIFECYCLE_POLLS]
        );
        // No more at a time, and none of them twice.
        assert!(polls.begin(due.clone(), MAX_LIFECYCLE_POLLS).is_empty());
        polls.running.remove("poe_3");
        let next = &due[MAX_LIFECYCLE_POLLS..];
        assert_eq!(polls.begin(due.clone(), MAX_LIFECYCLE_POLLS), next[..1]);

        // The first ones do not get on, and yet the others have their turn.
        polls.running.clear();
        assert_eq!(polls.begin(due.clone(), MAX_LIFECYCLE_POLLS), next[1..]);
        polls.running.clear();
        assert_eq!(polls.begin(due.clone(), MAX_LIFECYCLE_POLLS)[0], due[0]);
        assert_eq!(polls.queue.len(), due.len());
    }

    #[test]
    fn records_that_come_later_do_not_keep_an_earlier_one_from_its_turn() {
        let one = |poe_id: String| Due {
            poe_id,
            provider_id: "p1".to_string(),
            tx_hash: Some("00".to_string()),
        };
        let mut polls = Polls::default();
        // Every time a whole round of new ones comes, and stands before those that wait.
        let mut due = vec![one("early".to_string())];
        let mut rounds = 0;
        loop {
            for number in 0..MAX_LIFECYCLE_POLLS {
                due.insert(0, one(format!("{rounds}-{number}")));
            }
            rounds += 1;
            polls.running.clear();
            if polls
                .begin(due.clone(), MAX_LIFECYCLE_POLLS)
                .iter()
                .any(|one| one.poe_id == "early")
            {
                break;
            }
            assert!(rounds < 3, "it was passed over");
        }
        // What is due no more has no place.
        polls.running.clear();
        assert!(polls.begin(Vec::new(), MAX_LIFECYCLE_POLLS).is_empty());
        assert!(polls.queue.is_empty());
    }

    #[test]
    fn a_lock_ends_every_use_of_the_key_of_a_gateway() {
        let reads = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let keychain = CountingKeychain {
            inner: MockKeychain::new(),
            reads: std::sync::Arc::clone(&reads),
        };
        let (_dir, s) = app_state_with_keychain(Arc::new(keychain));
        add_active_gateway(&s, "p1");
        s.provider_manager().set_key("p1", b"key").unwrap();
        for number in 0..=MAX_LIFECYCLE_TRACKERS {
            let row = sent_row(&format!("poe_{number}"), "p1", "submitting");
            crate::db::sent::insert(&s.db().get().unwrap(), &row).unwrap();
        }
        let app = app_with(s);
        let s = app.state::<AppState>();
        let session = unlocked_session(&s);
        s.try_install_session(session, s.unlock_generation());
        s.reconcile_lifecycle_trackers(app.handle());
        assert_eq!(s.lifecycle_tracker_count(), MAX_LIFECYCLE_TRACKERS);
        let gateway = s.provider_manager().get_row("p1").unwrap();
        s.provider_manager().resolve_key(&gateway).unwrap();
        assert_eq!(
            reads.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "it is read once"
        );

        let asking = s.asking_token();
        s.lock_session();
        assert_eq!(s.lifecycle_tracker_count(), 0);
        assert!(s.trackers().waiting.is_empty());
        assert!(asking.is_cancelled() && !s.asking_token().is_cancelled());
        s.provider_manager().resolve_key(&gateway).unwrap();
        assert_eq!(
            reads.load(std::sync::atomic::Ordering::SeqCst),
            2,
            "it was not kept"
        );
    }
}
