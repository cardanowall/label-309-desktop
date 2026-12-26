//! The balance of the active gateway: a stream that follows it, and a first look right
//! after an unlock.
//!
//! Both need the key of the gateway, so they run only while the vault is open.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use tauri::Manager as _;
use tauri_specta::Event as _;

use super::AppState;
use crate::ipc::error::IpcError;
use crate::ipc::events::ProviderBalanceChanged;
use crate::provider::balance_stream::{self, BalanceSink, ProviderBalanceStream};

/// The stream that follows the balance, while there is one. It ends with a lock, with
/// another active gateway, and with the key it uses. Dropping it stops its reader.
#[derive(Default)]
pub(super) struct Balance {
    stream: Mutex<Place>,
    /// How many balances the window was told. Held while it is told one.
    told: Mutex<u64>,
}

/// Where the stream is.
#[derive(Default)]
struct Place {
    stream: Option<ProviderBalanceStream>,
    /// How many times it was emptied. Whoever fills it has emptied it before, and nobody
    /// since.
    turns: u64,
}

impl Place {
    /// End the stream, and whatever is on its way here. Returns whose turn it is now.
    fn empty(&mut self) -> u64 {
        self.stream = None;
        self.turns += 1;
        self.turns
    }
}

impl AppState {
    fn balance_stream(&self) -> MutexGuard<'_, Place> {
        self.balance
            .stream
            .lock()
            .expect("balance-stream Mutex poisoned")
    }

    /// The gateway whose balance is followed, if one is.
    #[cfg(test)]
    #[must_use]
    pub fn balance_stream_provider(&self) -> Option<String> {
        let place = self.balance_stream();
        let stream = place.stream.as_ref();
        stream.map(|s| s.provider_id().to_string())
    }

    fn balances_told(&self) -> MutexGuard<'_, u64> {
        let told = &self.balance.told;
        told.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Tell the window the balance of `account`, unless the vault was locked since
    /// `generation`. One that was asked for when `asked_after` balances had been told is
    /// dropped if there was another one since: that one is newer.
    fn tell_balance<R: tauri::Runtime>(
        &self,
        app: &tauri::AppHandle<R>,
        generation: u64,
        account: String,
        balance_usd_micros: String,
        asked_after: Option<u64>,
    ) {
        let mut told = self.balances_told();
        if asked_after.is_some_and(|before| before != *told) {
            return;
        }
        self.announce_while_open(generation, || {
            *told += 1;
            let _ = ProviderBalanceChanged {
                account,
                balance_usd_micros,
            }
            .emit(app);
        });
    }

    /// Stop following the balance, because the vault is locked.
    pub(super) fn stop_balance_stream(&self) {
        self.balance_stream().empty();
    }

    /// Follow the balance of the active gateway if the vault is open and the gateway has a
    /// key, and otherwise none. Called after everything that may have changed one of these.
    /// The stream begins anew, so that it has the address and the key there are now.
    ///
    /// The last one of these, which comes after the last change, decides, and so does a lock
    /// that comes after it: a stream is put in its place only if nobody has emptied that
    /// since. Nobody waits for the keychain with it.
    pub fn reconcile_balance_stream<R: tauri::Runtime>(&self, app: &tauri::AppHandle<R>) {
        let turn = self.balance_stream().empty();
        let gateways = self.provider_manager();
        let Some(active) = gateways.active().ok().flatten() else {
            return;
        };
        let generation = self.unlock_generation();
        let resolved = self.while_open_since(generation, || {
            let row = gateways.get_row(&active.id).ok()?;
            let key = gateways.resolve_key(&row).ok()??;
            Some((row, key))
        });
        let Some(Some((row, key))) = resolved else {
            return;
        };

        let app = app.clone();
        let account = crate::provider::account_of(&row);
        let sink: Arc<dyn BalanceSink> =
            Arc::new(balance_stream::FnSink(move |balance_usd_micros: String| {
                let state = app.state::<AppState>();
                state.tell_balance(&app, generation, account.clone(), balance_usd_micros, None);
            }));
        let mut place = self.balance_stream();
        if place.turns != turn {
            return;
        }
        let stream = place.stream.insert(balance_stream::new_stream(row.id));
        balance_stream::spawn_reader(stream.cancel_token(), row.base_url, key, sink);
    }

    /// Read the balance once, on a thread of the pool, so that it is there right after an
    /// unlock and not only with the first message of the stream. A read that fails is not
    /// told of, for the stream says the same soon.
    ///
    /// The key is had only while the vault is open, and a lock cancels the rest:
    /// what was not asked yet is not asked, and what was read is not told of.
    pub fn kick_balance_read<R: tauri::Runtime>(&self, app: &tauri::AppHandle<R>) {
        if !self.is_unlocked() {
            return;
        }
        let cancel = self.asking_token();
        let generation = self.unlock_generation();
        let Some(active) = self.provider_manager().active().ok().flatten() else {
            return;
        };
        let worker = self.worker().clone();
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            let _ = worker
                .run(cancel.clone(), move |_ctx| {
                    let state = app.state::<AppState>();
                    let built = state.while_open_since(generation, || {
                        let gateways = state.provider_manager();
                        let row = gateways.get_row(&active.id)?;
                        let (client, has_key) = gateways.build_client(&row)?;
                        let account = crate::provider::account_of(&row);
                        Ok::<_, IpcError>(has_key.then_some((client, account)))
                    });
                    let Some(Ok(Some((client, account)))) = built else {
                        return Ok(());
                    };
                    if cancel.is_cancelled() {
                        return Ok(());
                    }
                    let told = *state.balances_told();
                    let balance = crate::provider::client::fetch_balance(&client)?;
                    let balance = balance.balance_usd_micros;
                    state.tell_balance(&app, generation, account, balance, Some(told));
                    Ok::<(), IpcError>(())
                })
                .await;
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secret::SecretInput;
    use crate::state::testing::{
        add_active_gateway, app_state as state, app_state_with_keychain, app_with, unlock,
        unlocked_session, SlowKeychain,
    };
    use std::sync::mpsc;
    use std::time::Duration;
    use tauri::test::MockRuntime;
    use tauri::AppHandle;

    #[test]
    fn reconcile_balance_stream_starts_for_active_keyed_provider_only_when_unlocked() {
        // The balance stream is seeded by an unlock; without a convergence on unlock
        // the balance stays "—" forever. Prove the convergence: with a keyed active
        // provider, `reconcile_balance_stream` installs a stream ONLY when the session
        // is unlocked, and tears it down when locked.
        let (_dir, s) = state();
        // Store a real, resolvable key so `resolve_key` returns it (the keychain in
        // `state()` is a live `MockKeychain`). The first add auto-activates.
        let dto = s
            .provider_manager()
            .add("A".into(), "https://gw.example/api/v1".into())
            .unwrap();
        s.provider_manager().set_key(&dto.id, b"k").unwrap();
        assert!(
            s.provider_manager()
                .active()
                .unwrap()
                .is_some_and(|a| a.id == dto.id),
            "the keyed provider is active"
        );

        let app = app_with(s);
        let s = app.state::<AppState>();

        // Locked: convergence installs no stream (a stream needs the keychain key).
        s.reconcile_balance_stream(app.handle());
        assert!(
            s.balance_stream_provider().is_none(),
            "no stream while locked"
        );

        // Unlock, then converge: the stream handle is installed synchronously by
        // the reconcile. The reader will fail to connect (no server), but
        // the installed HANDLE is what we assert.
        let session = unlocked_session(&s);
        let (_, installed) = s.try_install_session(session, s.unlock_generation());
        assert!(installed, "the session installed");
        s.reconcile_balance_stream(app.handle());
        assert_eq!(
            s.balance_stream_provider().as_deref(),
            Some(dto.id.as_str()),
            "the convergence starts the stream for the active keyed provider on unlock"
        );

        // Teardown so the spawned reader does not outlive the test.
        s.stop_balance_stream();
    }

    /// The first look right after an unlock, and the stream, which was faster.
    #[test]
    fn an_older_balance_does_not_follow_a_newer_one() {
        let (_dir, s) = state();
        unlock(&s);
        let app = app_with(s);
        let s = app.state::<AppState>();
        let generation = s.unlock_generation();
        let (heard, hears) = mpsc::channel();
        ProviderBalanceChanged::listen(app.handle(), move |event| {
            heard.send(event.payload.balance_usd_micros).unwrap();
        });
        let tell = |balance: &str, asked_after| {
            let of = "a".to_string();
            s.tell_balance(app.handle(), generation, of, balance.into(), asked_after);
        };
        let asked_after = Some(*s.balances_told());
        tell("60", None);
        tell("100", asked_after);
        let asked_after = Some(*s.balances_told());
        tell("50", asked_after);
        // The window has let go of the balances with the lock.
        s.lock_session();
        tell("40", None);
        assert_eq!(hears.try_iter().collect::<Vec<_>>(), ["60", "50"]);
    }

    #[test]
    fn balance_read_is_refused_after_a_lock_or_generation_bump() {
        // The exact invariant the two looks of `kick_balance_read` enforce: a
        // one-shot balance read captured at a generation may resolve a key / emit a
        // balance ONLY while the session is unlocked AND the generation has not moved
        // since the capture.
        let (_dir, s) = state();
        let session = unlocked_session(&s);
        s.try_install_session(session, s.unlock_generation());

        // Unlocked, generation unchanged since capture: permitted.
        let captured = s.unlock_generation();
        assert!(
            s.is_open_since(captured),
            "an unlocked session at the captured generation may read"
        );

        // A lock lands (locks + bumps the generation): the captured read is refused
        // BOTH because the session is locked AND because the generation moved.
        s.lock_session();
        assert!(
            !s.is_open_since(captured),
            "a lock must refuse a balance read captured before it"
        );

        // A fresh unlock takes a NEW generation. The OLD captured generation is still
        // refused (it is stale — it belongs to the pre-lock session), while a read
        // captured at the new generation is permitted.
        let fresh = unlocked_session(&state().1);
        let (_, installed) = s.try_install_session(fresh, s.unlock_generation());
        assert!(installed, "a fresh unlock installs");
        assert!(
            !s.is_open_since(captured),
            "a generation captured before a lock+re-unlock is stale and refused"
        );
        let new_gen = s.unlock_generation();
        assert!(
            s.is_open_since(new_gen),
            "a read captured at the new generation is permitted"
        );
    }

    #[test]
    fn a_key_that_was_removed_is_not_followed_with_by_whoever_read_it_before() {
        let (keychain, is_asked, answer) = SlowKeychain::new();
        let (_dir, s) = app_state_with_keychain(Arc::new(keychain));
        add_active_gateway(&s, "p1");
        s.provider_manager().set_key("p1", b"key").unwrap();
        let app = app_with(s);
        let s = app.state::<AppState>();
        s.try_install_session(unlocked_session(&s), s.unlock_generation());

        let reconcile = || {
            let app = app.handle().clone();
            std::thread::spawn(move || app.state::<AppState>().reconcile_balance_stream(&app))
        };
        let before = reconcile();
        is_asked.recv().unwrap();
        s.provider_manager().clear_key("p1").unwrap();
        let after = reconcile();
        // Time for the later one to be done first, if it can be.
        std::thread::sleep(Duration::from_millis(100));
        answer.send(()).unwrap();
        before.join().unwrap();
        after.join().unwrap();
        assert_eq!(s.balance_stream_provider(), None);
    }

    #[test]
    fn a_lock_does_not_wait_for_the_keychain_and_nothing_is_done_with_its_answer() {
        let (keychain, is_asked, answer) = SlowKeychain::new();
        let (_dir, s) = app_state_with_keychain(Arc::new(keychain));
        add_active_gateway(&s, "p1");
        s.provider_manager().set_key("p1", b"key").unwrap();
        let app = app_with(s);
        let s = app.state::<AppState>();
        s.try_install_session(unlocked_session(&s), s.unlock_generation());

        let in_the_background = |what: fn(&AppHandle<MockRuntime>)| {
            let app = app.handle().clone();
            let (done, is_done) = mpsc::channel();
            std::thread::spawn(move || {
                what(&app);
                done.send(()).unwrap();
            });
            is_done
        };
        let is_reconciled =
            in_the_background(|app| app.state::<AppState>().reconcile_balance_stream(app));
        is_asked.recv().unwrap();
        let is_locked = in_the_background(|app| {
            app.state::<AppState>().lock_session();
        });
        let waited = is_locked.recv_timeout(Duration::from_secs(5));
        answer.send(()).unwrap();
        is_reconciled.recv().unwrap();
        assert!(waited.is_ok(), "the lock waited for the keychain");
        assert_eq!(s.balance_stream_provider(), None);

        // The key was read, and is not kept either.
        s.try_install_session(
            s.vault()
                .unlock_passphrase(&SecretInput::new("correct horse battery staple".into()))
                .unwrap(),
            s.unlock_generation(),
        );
        answer.send(()).unwrap();
        s.reconcile_balance_stream(app.handle());
        assert!(is_asked.try_recv().is_ok(), "the key was kept over a lock");
    }

    #[test]
    fn the_stream_is_always_that_of_the_active_gateway() {
        let (_dir, s) = state();
        for (id, url) in [
            ("A", "https://a.example/api/v1"),
            ("B", "https://b.example/api/v1"),
        ] {
            let gateway = s.provider_manager().add(id.into(), url.into()).unwrap();
            s.provider_manager()
                .set_key(&gateway.id, id.as_bytes())
                .unwrap();
        }
        let app = app_with(s);
        let s = app.state::<AppState>();
        s.try_install_session(unlocked_session(&s), s.unlock_generation());
        let gateways = s.provider_manager().list().unwrap();
        for gateway in gateways.iter().chain(&gateways) {
            s.provider_manager().set_active(&gateway.id).unwrap();
            s.reconcile_balance_stream(app.handle());
            assert_eq!(s.balance_stream_provider().as_ref(), Some(&gateway.id));
        }
        s.lock_session();
        assert_eq!(s.balance_stream_provider(), None);
    }
}
