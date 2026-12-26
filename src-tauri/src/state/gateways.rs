//! Changes of the gateways, which wait for the publications that rely on them.

use super::AppState;
use crate::ipc::error::{IpcError, IpcErrorCode};
use crate::provider::{NoKey, ProviderManager};

fn gateway_in_use() -> IpcError {
    IpcError::new(
        IpcErrorCode::GatewayInUse,
        "A publication on this gateway is not finished.",
    )
}

impl AppState {
    /// Do `work` while no gateway is changed or removed.
    pub fn while_gateways_stay<T>(&self, work: impl FnOnce() -> T) -> T {
        let _guard = self
            .gateway_changes
            .lock()
            .expect("provider-lifecycle Mutex poisoned");
        work()
    }

    /// The key of a gateway, for one request made right away.
    ///
    /// # Errors
    ///
    /// Returns why there is none to be had.
    pub fn key_of_gateway(
        &self,
        provider: &crate::db::models::Provider,
    ) -> Result<zeroize::Zeroizing<String>, NoKey> {
        let resolved = self.while_open_since(self.unlock_generation(), || {
            self.provider_manager().resolve_key(provider)
        });
        match resolved {
            None => Err(NoKey::Locked),
            Some(Err(_)) => Err(NoKey::Unavailable),
            Some(Ok(key)) => key.ok_or(NoKey::Missing),
        }
    }

    /// Find out whether the app may have the keys of the gateways, whichever is the active one.
    pub fn look_for_keys(&self) {
        let Ok(gateways) = self.gateways() else {
            return;
        };
        self.while_open_since(self.unlock_generation(), || {
            self.provider_manager().look_for_keys(&gateways);
        });
    }

    /// The client of a gateway with its key, and whether there is one, as long as the vault
    /// has been open since `unlock_generation`.
    ///
    /// # Errors
    ///
    /// Refuses once the vault was locked, or returns why the client cannot be made.
    pub fn keyed_client(
        &self,
        unlock_generation: u64,
        provider: &crate::db::models::Provider,
    ) -> Result<(cardanowall::client::Label309Client, bool), IpcError> {
        self.while_open_since(unlock_generation, || {
            self.provider_manager().build_client(provider)
        })
        .ok_or_else(IpcError::locked)?
    }

    /// Give a gateway another label or address.
    ///
    /// # Errors
    ///
    /// [`IpcErrorCode::GatewayInUse`](crate::ipc::error::IpcErrorCode::GatewayInUse) for
    /// another address while a publication keeps the gateway as it is, or the error of
    /// [`ProviderManager::update`](crate::provider::ProviderManager::update).
    pub fn update_provider(
        &self,
        id: &str,
        label: String,
        base_url: String,
    ) -> Result<crate::provider::UpdatedProvider, IpcError> {
        self.while_gateways_stay(|| {
            let gateways = self.provider_manager();
            if !gateways.is_at(id, &base_url)? && self.publications_on(id)?.contains(&true) {
                return Err(gateway_in_use());
            }
            gateways.update(id, label, base_url)
        })
    }

    /// Give a gateway a key, the first one or another one.
    ///
    /// # Errors
    ///
    /// [`IpcErrorCode::GatewayInUse`](crate::ipc::error::IpcErrorCode::GatewayInUse) while
    /// a publication keeps the gateway as it is, or the error of
    /// [`ProviderManager::set_key`](crate::provider::ProviderManager::set_key).
    pub fn set_provider_key(
        &self,
        id: &str,
        key: &[u8],
    ) -> Result<crate::provider::dto::ProviderDto, IpcError> {
        self.change_gateway(id, |gateways| gateways.set_key(id, key))
    }

    /// Take the key of a gateway away.
    ///
    /// # Errors
    ///
    /// [`IpcErrorCode::GatewayInUse`](crate::ipc::error::IpcErrorCode::GatewayInUse) while
    /// a publication keeps the gateway as it is, or the error of
    /// [`ProviderManager::clear_key`](crate::provider::ProviderManager::clear_key).
    pub fn clear_provider_key(
        &self,
        id: &str,
    ) -> Result<crate::provider::dto::ProviderDto, IpcError> {
        self.change_gateway(id, |gateways| gateways.clear_key(id))
    }

    /// Apply a confirmed provider delete: remove the row with its key (the fallible
    /// step), then converge the sync engine and tear down the balance stream if it
    /// belonged to this provider.
    ///
    /// The delete runs FIRST and short-circuits on failure: a row that could not be
    /// removed is still there, so the engine and stream MUST keep running for the
    /// still-present provider. Only on a successful delete does the per-provider
    /// runtime converge. Keeping this as one synchronous helper (separate from the
    /// `delete_provider` command, which owns the native confirm dialog) makes the
    /// delete-failure contract — engine untouched on a failed delete — directly
    /// testable under a mock runtime.
    ///
    /// Generic over the Tauri runtime so a mock runtime can drive it in tests;
    /// production passes the real `AppHandle`.
    ///
    /// # Errors
    ///
    /// Propagates the [`ProviderManager::delete`](crate::provider::ProviderManager::delete)
    /// failure (e.g. keychain unavailable) without touching the engine or stream.
    pub fn apply_provider_delete<R: tauri::Runtime>(
        &self,
        app: &tauri::AppHandle<R>,
        id: &str,
    ) -> Result<(), IpcError> {
        // No publication can begin on the gateway between the look and the removal. The
        // rest comes after that, so that no other lifecycle lock is taken meanwhile.
        self.while_gateways_stay(|| {
            // A publication that waits can be continued only here, so the user gives it up
            // first.
            if !self.publications_on(id)?.is_empty() {
                return Err(gateway_in_use());
            }
            // Stop this provider's LIVE trackers BEFORE the row delete: each holds a
            // copy of the key being destroyed, and the row delete cascades to NULL the
            // Sent rows' `provider_id` (so they could no longer be matched afterward).
            // Stopping here means no tracker keeps reading with the deleted account's
            // bearer, and the resolve-by-row still works because the rows still point
            // at this provider. This runs only on the success path — `delete` below
            // short-circuits on a keychain failure, leaving the row (and its trackers)
            // intact for a retry.
            self.stop_lifecycle_trackers_for_provider(id);
            // Delete (the fallible step). On failure the engine and balance stream are
            // left running for the still-present provider; the trackers stopped just
            // above are restarted by the periodic lifecycle reconcile (the row and its
            // key are still present), so a failed delete self-heals.
            self.provider_manager().delete(id)
        })?;

        // The deleted provider is gone, so reconcile reads the authoritative state and
        // converges the sync engine — stopping it if this was the active provider (and
        // starting the new active's, or none). Race-free against a concurrent switch:
        // reconcile reads the post-delete active provider, not a captured id.
        self.reconcile_sync(app);

        self.reconcile_balance_stream(app);
        Ok(())
    }

    /// Change the gateway `id`, unless a publication keeps it as it is.
    fn change_gateway<T>(
        &self,
        id: &str,
        change: impl FnOnce(&ProviderManager) -> Result<T, IpcError>,
    ) -> Result<T, IpcError> {
        self.while_gateways_stay(|| {
            if self.publications_on(id)?.contains(&true) {
                Err(gateway_in_use())
            } else {
                change(self.provider_manager())
            }
        })
    }

    /// Whether the gateway `id` has not said yet what became of a record that was sent to
    /// it, and nobody else can: the user gave up the publication, or the record is in Sent
    /// without a transaction.
    ///
    /// # Errors
    ///
    /// Returns [`IpcError::internal`] if the database cannot be read.
    pub fn gateway_owes_an_answer(&self, id: &str) -> Result<bool, IpcError> {
        let conn = self.db.get().map_err(|_| IpcError::internal())?;
        crate::db::publications::is_owed_an_answer(&conn, id).map_err(|_| IpcError::internal())
    }

    /// The publications on the gateway `id`, and for each whether it keeps the gateway as
    /// it is: it is running, or the gateway is being asked about a record it was sent.
    /// Another address or key can lead to another account, which would not know the record
    /// and would charge for it again. One that waits for the user is no obstacle: another
    /// key may be what it waits for.
    fn publications_on(&self, id: &str) -> Result<Vec<bool>, IpcError> {
        let publications = {
            let conn = self.db.get().map_err(|_| IpcError::internal())?;
            crate::db::publications::on_provider(&conn, id).map_err(|_| IpcError::internal())?
        };
        Ok(publications
            .into_iter()
            .map(|(id, is_asked_about)| is_asked_about || self.publishes.has_job(&id))
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::models::Provider;
    use crate::db::{providers, publications};
    use crate::publish::running::RunningPublish;
    use crate::state::testing::{add_active_gateway, app_state as state, app_with};
    use tauri::Manager as _;
    use tempfile::TempDir;

    /// What a publication is doing.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Doing {
        Running,
        /// A record was sent, and the gateway is asked what became of it.
        Asking,
        /// It waits for the user.
        Waiting,
    }

    /// A state with the gateway `p1`, which has a key and a publication on it. The handle
    /// is what a job holds.
    fn with_publication(doing: Doing) -> (TempDir, AppState, Option<RunningPublish>) {
        let (dir, s) = state();
        add_active_gateway(&s, "p1");
        s.provider_manager().set_key("p1", b"key").unwrap();
        let mut conn = s.db().get().unwrap();
        let mut publication = crate::fixtures::publication("one", "p1");
        if doing == Doing::Waiting {
            publication.stopped_by = Some(IpcErrorCode::NoActiveProvider.as_str().to_string());
        }
        publications::insert(&mut conn, &publication, &[crate::fixtures::part(1)], None).unwrap();
        publications::set_may_be_published(&conn, "one", 0, doing != Doing::Running).unwrap();
        let running = (doing == Doing::Running).then(|| {
            let begun = s.publishes().begin("one", || Ok::<_, ()>(()));
            begun.unwrap().unwrap()
        });
        drop(conn);
        (dir, s, running)
    }

    fn is_in_use<T>(changed: Result<T, IpcError>) -> bool {
        match changed {
            Ok(_) => false,
            Err(error) => {
                assert_eq!(error.code, IpcErrorCode::GatewayInUse);
                true
            }
        }
    }

    #[test]
    fn a_gateway_keeps_its_address_and_key_while_a_publication_needs_them() {
        const ELSEWHERE: &str = "https://elsewhere.example";
        for doing in [Doing::Running, Doing::Asking] {
            let (_dir, s, _running) = with_publication(doing);
            assert!(is_in_use(s.set_provider_key("p1", b"another")), "{doing:?}");
            assert!(is_in_use(s.clear_provider_key("p1")), "{doing:?}");
            let moved = s.update_provider("p1", "New".to_string(), ELSEWHERE.to_string());
            assert!(is_in_use(moved), "{doing:?}");
            let gateway = s.provider_manager().get_row("p1").unwrap();
            assert_eq!(gateway.base_url, "https://gateway.example");
            assert_eq!(
                *s.provider_manager().resolve_key(&gateway).unwrap().unwrap(),
                "key"
            );
            // Another name leads to no other account.
            let renamed = s
                .update_provider("p1", "New".to_string(), "https://gateway.example/".into())
                .unwrap();
            assert_eq!(renamed.provider.label, "New");
            assert!(renamed.provider.has_key);
        }
    }

    #[test]
    fn a_job_that_asks_keeps_its_gateway_whatever_the_reason_it_stopped_for() {
        let (_dir, s, _) = with_publication(Doing::Waiting);
        let job = s.publishes().begin_asking("one");
        assert!(is_in_use(s.set_provider_key("p1", b"another")));
        drop(job);
        assert!(!is_in_use(s.set_provider_key("p1", b"another")));
    }

    #[test]
    fn what_was_given_up_does_not_prevent_that_a_gateway_is_removed() {
        let (_dir, s, _) = with_publication(Doing::Asking);
        crate::publish::control::give_up(&s, "one").unwrap();
        // The user is told what they lose with it.
        assert!(s.gateway_owes_an_answer("p1").unwrap());
        assert!(!s.gateway_owes_an_answer("p2").unwrap());
        let app = app_with(s);
        let s = app.state::<AppState>();
        assert!(!is_in_use(s.apply_provider_delete(app.handle(), "p1")));
    }

    #[test]
    fn a_gateway_owes_an_answer_until_the_chain_can_be_asked() {
        let (_dir, s) = state();
        add_active_gateway(&s, "p1");
        let owes = || s.gateway_owes_an_answer("p1").unwrap();
        let conn = s.db().get().unwrap();
        for (status, tx_hash, expected) in [
            ("confirmed", Some("aa"), false),
            ("failed", None, false),
            ("confirming", Some("bb"), false),
            ("submitting", None, true),
        ] {
            let row = crate::db::models::SentRow {
                tx_hash: tx_hash.map(str::to_string),
                ..crate::state::testing::sent_row(status, "p1", status)
            };
            crate::db::sent::insert(&conn, &row).unwrap();
            assert_eq!(owes(), expected, "{status}");
        }
    }

    #[test]
    fn a_publication_that_waits_for_another_key_does_not_prevent_it() {
        let (_dir, s, _) = with_publication(Doing::Waiting);
        assert!(!is_in_use(s.set_provider_key("p1", b"another")));
    }

    #[test]
    fn a_gateway_with_a_publication_that_is_not_finished_is_not_removed() {
        for doing in [Doing::Running, Doing::Asking, Doing::Waiting] {
            let (_dir, s, running) = with_publication(doing);
            let app = app_with(s);
            let s = app.state::<AppState>();
            assert!(!s.gateway_owes_an_answer("p1").unwrap(), "{doing:?}");
            let removed = s.apply_provider_delete(app.handle(), "p1");
            assert!(is_in_use(removed), "{doing:?}");
            assert!(s.provider_manager().get_row("p1").is_ok());
            drop(running);
            crate::publish::control::give_up(&s, "one").unwrap();
            assert!(!is_in_use(s.apply_provider_delete(app.handle(), "p1")));
            assert!(s.provider_manager().get_row("p1").is_err());
        }
    }

    #[test]
    fn a_failed_provider_delete_leaves_the_running_engine_untouched() {
        // The delete-failure contract: `apply_provider_delete` removes the row FIRST; if
        // that fails (here as with a full disk), the helper must short-circuit and leave
        // the engine + the row intact so the still-present provider keeps syncing.
        let (_dir, s) = state();
        {
            let conn = s.db().get().unwrap();
            providers::insert(
                &conn,
                &Provider {
                    api_key_ref: Some("provider/p1".to_string()),
                    is_active: true,
                    ..crate::fixtures::provider("p1", false)
                },
            )
            .unwrap();
            providers::set_active(&conn, "p1").unwrap();
            let refuse = "CREATE TRIGGER no_removal BEFORE DELETE ON provider \
                 BEGIN SELECT RAISE(ABORT, 'full'); END;";
            conn.execute_batch(refuse).unwrap();
        }
        s.set_sync_enabled(true).unwrap();
        let app = app_with(s);
        let s = app.state::<AppState>();

        // Bring the engine up bound to p1.
        s.reconcile_sync(app.handle());
        assert_eq!(
            s.sync_engine_target().map(|t| t.provider_id).as_deref(),
            Some("p1")
        );
        let token_before = s.sync_engine().as_ref().unwrap().cancel_token();

        let refused = s.apply_provider_delete(app.handle(), "p1");
        assert!(refused.is_err());

        // The engine is untouched (same provider, same token — never restarted), and
        // the row still exists for the still-present provider.
        assert_eq!(
            s.sync_engine_target().map(|t| t.provider_id).as_deref(),
            Some("p1"),
            "a failed delete must not stop the engine"
        );
        let token_after = s.sync_engine().as_ref().unwrap().cancel_token();
        assert!(
            !token_before.is_cancelled() && !token_after.is_cancelled(),
            "the original engine keeps running after a failed delete"
        );
        assert!(
            s.provider_manager().get_row("p1").is_ok(),
            "a failed delete must leave the provider row intact"
        );
    }
}
