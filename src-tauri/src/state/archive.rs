//! Writing an archive of what is here, and taking one over.
//!
//! The archive that the user has open is held here from the moment they gave its passphrase
//! until they have taken it over or put it away. It can have seeds in it, so a lock puts it
//! away too.

use std::collections::HashSet;
use std::sync::{Mutex, MutexGuard, PoisonError};

use super::AppState;
use crate::archive::{Contents, GatewayKey, Secrets};
use crate::clock::now_unix;
use crate::db::archive::{ArchivedGateway, Choices, ContactConflict, Merged};
use crate::db::models::Provider;
use crate::db::providers;
use crate::ipc::error::{IpcError, IpcErrorCode};
use crate::provider::{account_with, NoKey};
use crate::vault::bundle::IdentityEntry;
use crate::vault::projection::PublicKeys;

/// The archive the user has open.
#[derive(Default)]
pub(super) struct OpenArchive(Mutex<Held>);

#[derive(Default)]
struct Held {
    /// The id the window has given the one it wants, from the moment it asks for it to be
    /// opened. Every opening has its own, so what is said of one never touches another.
    id: Option<String>,
    /// `None` while it is being opened or taken over.
    contents: Option<Contents>,
}

impl Held {
    fn is(&self, id: &str) -> bool {
        self.id.as_deref() == Some(id)
    }
}

impl OpenArchive {
    fn lock(&self) -> MutexGuard<'_, Held> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// What the user wants of an archive, beyond what everybody can read of it.
#[derive(Debug, Clone, Default)]
pub struct Wanted {
    pub identities: bool,
    pub keys: bool,
    /// The signing keys of the contacts who are to be as they are in the archive.
    pub contacts: Vec<String>,
}

/// What an archive has that is not here.
#[derive(Debug)]
pub struct Comparison {
    pub created_at: i64,
    /// How many identities are in it, and how many of them are not here. `None` if it was
    /// made without them.
    pub identities: Option<(u32, u32)>,
    /// The API keys in it. `None` if it was made without them.
    pub keys: Option<Keys>,
    pub merged: Merged,
    pub conflicts: Vec<ContactConflict>,
}

/// The API keys of an archive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Keys {
    pub total: u32,
    /// How many are for a gateway that has none here.
    pub new: u32,
    /// How many are for a gateway that has another one here, which it keeps.
    pub others_here: u32,
}

/// A gateway that is not as the user wanted it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GatewayName {
    pub label: String,
    pub base_url: String,
}

/// What came of taking an archive over.
#[derive(Debug, PartialEq, Eq)]
pub struct Taken {
    /// How many identities are new.
    pub identities: u32,
    /// How many gateways have a key now that had none.
    pub keys: u32,
    /// The gateways that could not be given theirs.
    pub without_key: Vec<GatewayName>,
    pub merged: Merged,
}

fn gone() -> IpcError {
    IpcError::new(IpcErrorCode::Cancelled, "The archive is not open any more.")
}

fn count(items: usize) -> u32 {
    u32::try_from(items).unwrap_or(u32::MAX)
}

impl AppState {
    /// What an archive of now has in it: the identities if `entries` gives them, and the API
    /// keys if they are wanted. And the gateways whose key was wanted and is gone from the
    /// keychain.
    ///
    /// Not under the lock of the session: the keys are had under it one by one.
    ///
    /// # Errors
    ///
    /// [`IpcErrorCode::KeychainUnavailable`] if a key cannot be read, for whoever asked for
    /// them would rely on them; [`IpcErrorCode::Locked`]; an internal error; and those of
    /// `entries`.
    pub fn archive_contents(
        &self,
        entries: impl FnOnce() -> Result<Option<Vec<IdentityEntry>>, IpcError>,
        with_keys: bool,
    ) -> Result<(Contents, Vec<GatewayName>), IpcError> {
        // The keys are those of the gateways that the data has.
        self.while_gateways_stay(|| {
            let mut without_key = Vec::new();
            let keys = if with_keys {
                Some(self.keys_of_gateways(&mut without_key)?)
            } else {
                None
            };
            let data = self.db.archive().map_err(|_| IpcError::internal())?;
            // After the data, so that no identity that this speaks of is without its seed.
            let identities = entries()?;
            let contents = Contents {
                created_at: now_unix(),
                secrets: Secrets { identities, keys },
                data,
            };
            Ok((contents, without_key))
        })
    }

    fn keys_of_gateways(
        &self,
        without_key: &mut Vec<GatewayName>,
    ) -> Result<Vec<GatewayKey>, IpcError> {
        let mut keys = Vec::new();
        for gateway in self.gateways()? {
            if gateway.api_key_ref.is_none() {
                continue;
            }
            match self.key_of_gateway(&gateway) {
                Ok(key) => keys.push(GatewayKey {
                    gateway: gateway.id,
                    key,
                }),
                Err(NoKey::Missing) => without_key.push(name_of(gateway)),
                Err(NoKey::Locked) => return Err(IpcError::locked()),
                Err(NoKey::Unavailable) => return Err(keychain_unavailable()),
            }
        }
        Ok(keys)
    }

    pub(super) fn gateways(&self) -> Result<Vec<Provider>, IpcError> {
        let conn = self.db.get().map_err(|_| IpcError::internal())?;
        providers::list(&conn).map_err(|_| IpcError::internal())
    }

    /// The window is about to have an archive opened, by this id. The one that is open is put
    /// away.
    pub fn begin_archive(&self, id: String) {
        *self.archive.lock() = Held {
            id: Some(id),
            contents: None,
        };
    }

    /// Hold the archive that was begun by this id, and say what is in it.
    ///
    /// # Errors
    ///
    /// [`IpcErrorCode::Cancelled`] if it is not wanted any more: the vault was locked since,
    /// or the user has put it away or begun with another one. Or an internal error.
    pub fn hold_archive(&self, id: &str, mut contents: Contents) -> Result<Comparison, IpcError> {
        if contents.secrets.keys.is_some() {
            // Whoever is told that the keys are here does not take them over. So it is worth
            // another question whether they are.
            self.keychain().ask_again();
        }
        let comparison = self.compare(&mut contents)?;
        let mut held = self.archive.lock();
        if !held.is(id) {
            return Err(gone());
        }
        held.contents = Some(contents);
        Ok(comparison)
    }

    /// Say anew what is in the open archive with this id: a part of it may have come in, or
    /// the vault may be open by now.
    ///
    /// # Errors
    ///
    /// [`IpcErrorCode::Cancelled`] if it is not open any more, or an internal error.
    pub fn compare_archive(&self, id: &str) -> Result<Comparison, IpcError> {
        let mut contents = self.lend_archive(id)?;
        let comparison = self.compare(&mut contents);
        if !self.give_back_archive(id, contents) {
            return Err(gone());
        }
        comparison
    }

    /// Take the open archive out while something is done with it: a lock does not wait for
    /// that.
    fn lend_archive(&self, id: &str) -> Result<Contents, IpcError> {
        let mut held = self.archive.lock();
        if !held.is(id) {
            return Err(gone());
        }
        held.contents.take().ok_or_else(gone)
    }

    /// Put it back, unless it was put away meanwhile. Returns whether it is still open.
    fn give_back_archive(&self, id: &str, contents: Contents) -> bool {
        let mut held = self.archive.lock();
        if held.is(id) {
            held.contents = Some(contents);
            return true;
        }
        false
    }

    fn compare(&self, contents: &mut Contents) -> Result<Comparison, IpcError> {
        let choices = Choices {
            running: self.publishes.ids(),
            ..Choices::default()
        };
        let compared = self.db.compare(&mut contents.data, &choices);
        let (merged, conflicts) = compared.map_err(|_| IpcError::internal())?;
        Ok(Comparison {
            created_at: contents.created_at,
            identities: self.new_identities(contents)?,
            keys: self.new_keys(contents, &merged.gateways)?,
            merged,
            conflicts,
        })
    }

    fn new_keys(
        &self,
        contents: &Contents,
        gateways: &[ArchivedGateway],
    ) -> Result<Option<Keys>, IpcError> {
        let Some(keys) = &contents.secrets.keys else {
            return Ok(None);
        };
        let here = self.gateways()?;
        let mut counted = Keys {
            total: count(keys.len()),
            new: 0,
            others_here: 0,
        };
        for key in keys {
            let gateway = gateways.iter().find(|one| one.archived_id == key.gateway);
            let gateway = gateway.ok_or_else(IpcError::internal)?;
            let known = here.iter().find(|known| known.id == gateway.id);
            match known {
                Some(known) if !self.lacks_key(known) => {
                    let account = account_with(&known.base_url, key.key.as_bytes());
                    counted.others_here += u32::from(known.account != Some(account));
                }
                _ => counted.new += 1,
            }
        }
        Ok(Some(counted))
    }

    /// Whether a gateway has no key, or one that is gone from the keychain. That is told while
    /// the vault is locked, too: whoever is not told that keys are missing does not take over
    /// those of the archive.
    fn lacks_key(&self, gateway: &Provider) -> bool {
        gateway.api_key_ref.is_none() || self.provider_manager().has_lost_key(gateway)
    }

    /// How many identities are in it, and how many of them are not here.
    fn new_identities(&self, contents: &Contents) -> Result<Option<(u32, u32)>, IpcError> {
        let Some(entries) = &contents.secrets.identities else {
            return Ok(None);
        };
        // As the vault itself says, which can be asked while it is locked. The database may
        // know identities of a vault that is not there any more. One that cannot be read has
        // none for whoever restores them.
        let here = self.identity_projections().unwrap_or_default();
        let here: HashSet<_> = here.into_iter().map(|known| known.ed25519_pub).collect();
        let mut new = HashSet::new();
        for entry in entries {
            let key = PublicKeys::of_seed(entry.seed.expose())?.ed25519;
            let key = cardanowall::hex::encode(&key);
            if !here.contains(&key) {
                new.insert(key);
            }
        }
        Ok(Some((count(entries.len()), count(new.len()))))
    }

    /// Put the archive with this id away, or stop opening it.
    pub fn close_archive(&self, id: &str) {
        let mut held = self.archive.lock();
        if held.is(id) {
            *held = Held::default();
        }
    }

    /// Put away whatever archive there is.
    pub fn forget_archive(&self) {
        *self.archive.lock() = Held::default();
    }

    /// Take over the open archive with this id, as far as it is `wanted`. It is put away
    /// then, or stays open when that failed.
    ///
    /// The identities come first, for the rest refers to them, and the keys last. What was
    /// done before an error stays done, and is found when it is tried again. A key that could
    /// not be written, or not any more because the vault was locked, is no error: the outcome
    /// says which gateways are without theirs.
    ///
    /// # Errors
    ///
    /// - [`IpcErrorCode::Cancelled`]: this archive is not open any more;
    /// - [`IpcErrorCode::BeingReplaced`]: the app is;
    /// - [`IpcErrorCode::Locked`]: the identities or the keys are wanted, and the vault is not
    ///   open;
    /// - the errors of writing the vault and the database.
    pub fn take_archive(&self, id: &str, wanted: &Wanted) -> Result<Taken, IpcError> {
        // Interrupted, it would leave only a part of it here.
        let _work = self.saves.begin_work()?;
        // A lock puts the archive away. So the vault of an archive that is there after this is
        // the one that was open when the user wanted it.
        let generation = self.unlock_generation();
        let mut contents = self.lend_archive(id)?;
        let taken = self.take(&mut contents, wanted, generation);
        if taken.is_ok() {
            self.close_archive(id);
        } else {
            self.give_back_archive(id, contents);
        }
        taken
    }

    fn take(
        &self,
        contents: &mut Contents,
        wanted: &Wanted,
        generation: u64,
    ) -> Result<Taken, IpcError> {
        if wanted.keys && !self.is_unlocked() {
            return Err(IpcError::locked());
        }
        let entries = contents.secrets.identities.as_deref();
        let identities = match entries.filter(|_| wanted.identities) {
            Some(entries) => self.change_vault(|vault, session| {
                if self.unlock_generation() != generation {
                    return Err(IpcError::locked());
                }
                Ok(vault.add_identities(session, entries)?)
            })?,
            None => 0,
        };
        // No publication begins on a gateway, and no gateway changes, until all of it is
        // here.
        self.while_gateways_stay(|| {
            let choices = Choices {
                contacts: wanted.contacts.clone(),
                running: self.publishes.ids(),
            };
            let merged = self.db.merge(&mut contents.data, &choices);
            let mut taken = Taken {
                identities,
                keys: 0,
                without_key: Vec::new(),
                merged: merged.map_err(|_| IpcError::internal())?,
            };
            let keys = contents.secrets.keys.iter().flatten();
            for key in keys.filter(|_| wanted.keys) {
                let mut gateways = taken.merged.gateways.iter();
                let gateway = gateways.find(|one| one.archived_id == key.gateway);
                let gateway = gateway.ok_or_else(IpcError::internal)?;
                match self.give_key(&gateway.id, key.key.as_bytes(), generation) {
                    Ok(is_new) => taken.keys += u32::from(is_new),
                    Err(_) => taken.without_key.push(GatewayName {
                        label: gateway.label.clone(),
                        base_url: gateway.base_url.clone(),
                    }),
                }
            }
            Ok(taken)
        })
    }

    /// Give a gateway the key, unless it has one. Returns whether it has this one now.
    /// `generation` is that of the vault that was open when the user wanted the key: after a
    /// lock no gateway gets one.
    fn give_key(&self, id: &str, key: &[u8], generation: u64) -> Result<bool, IpcError> {
        let gateways = &self.provider_manager;
        let gateway = gateways.get_row(id)?;
        let known = self.while_open_since(generation, || gateways.resolve_key(&gateway));
        if known.ok_or_else(IpcError::locked)??.is_some() {
            return Ok(false);
        }
        let is_wanted = || self.is_open_since(generation);
        gateways.set_key_while(id, key, is_wanted).map(|_| true)
    }
}

fn name_of(gateway: Provider) -> GatewayName {
    GatewayName {
        label: gateway.label,
        base_url: gateway.base_url,
    }
}

fn keychain_unavailable() -> IpcError {
    IpcError::new(
        IpcErrorCode::KeychainUnavailable,
        "The system keychain cannot be read.",
    )
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;
    use crate::db::{contacts, publications, sent};
    use crate::provider::provider_fingerprint;
    use crate::secret::SecretInput;
    use crate::state::testing::{add_active_gateway, app_state, unlock};
    use crate::vault::projection::IdentityProjection;

    const ALL: fn() -> Wanted = || Wanted {
        identities: true,
        keys: true,
        contacts: Vec::new(),
    };

    /// A device with an open vault.
    fn device() -> (TempDir, AppState) {
        let (dir, state) = app_state();
        unlock(&state);
        (dir, state)
    }

    fn add_identity(state: &AppState, seed: u8) -> IdentityProjection {
        state
            .change_vault(|vault, session| {
                vault.add_identity(session, &[seed; 32], format!("Identity {seed}"))
            })
            .unwrap()
    }

    /// A device with an identity, a gateway with a key, a contact, a record in Sent, and a
    /// publication that is not finished.
    fn used_device() -> (TempDir, AppState) {
        let (dir, state) = device();
        let identity = add_identity(&state, 1);
        add_active_gateway(&state, "p1");
        state.set_provider_key("p1", b"the-key").unwrap();
        let mut conn = state.db().get().unwrap();
        contacts::upsert(&conn, &crate::fixtures::contact([9; 32], "Ben")).unwrap();
        let mut record = crate::fixtures::sent("poe-1", "confirmed");
        record.record_sha256 = "a".to_string();
        record.identity_id = Some(identity.identity_id.clone());
        record.provider_id = Some("p1".to_string());
        sent::insert(&conn, &record).unwrap();
        let gateway = state.provider_manager().get_row("p1").unwrap();
        let mut publication = crate::fixtures::publication("one", "p1");
        publication.provider_fingerprint = provider_fingerprint(&gateway);
        let part = crate::fixtures::part(1);
        publications::insert(&mut conn, &publication, &[part], None).unwrap();
        drop(conn);
        (dir, state)
    }

    fn unlock_again(state: &AppState) {
        let passphrase = SecretInput::new("correct horse battery staple".to_string());
        let session = state.vault().unlock_passphrase(&passphrase).unwrap();
        state.try_install_session(session, state.unlock_generation());
    }

    /// The archive of `from`, with everything that is secret in it.
    fn archive_of(from: &AppState) -> Contents {
        let entries = || from.with_session(|session| Ok(Some(session.entries())));
        let (archived, without_key) = from.archive_contents(entries, true).unwrap();
        assert_eq!(without_key, []);
        archived
    }

    fn keys(total: u32, new: u32, others_here: u32) -> Option<Keys> {
        Some(Keys {
            total,
            new,
            others_here,
        })
    }

    fn name_of_p1() -> GatewayName {
        GatewayName {
            label: "Provider p1".to_string(),
            base_url: "https://gateway.example".to_string(),
        }
    }

    /// The id of the archive in the tests that open one at a time.
    const ID: &str = "an archive";

    fn open(state: &AppState, contents: Contents) -> Comparison {
        state.begin_archive(ID.to_string());
        state.hold_archive(ID, contents).unwrap()
    }

    fn code<T: std::fmt::Debug>(outcome: Result<T, IpcError>) -> IpcErrorCode {
        outcome.unwrap_err().code
    }

    fn signing_keys(state: &AppState) -> Vec<String> {
        let identities = state.identity_projections().unwrap();
        identities.into_iter().map(|one| one.ed25519_pub).collect()
    }

    #[test]
    fn nothing_is_taken_over_while_the_app_is_replaced() {
        let (_from_dir, from) = used_device();
        let (_to_dir, to) = device();
        open(&to, archive_of(&from));
        let all = Wanted {
            identities: true,
            keys: true,
            contacts: Vec::new(),
        };
        let quiet = to.keep_quiet().unwrap();
        let refused = to.take_archive(ID, &all);
        assert_eq!(code(refused), IpcErrorCode::BeingReplaced);
        drop(quiet);
        assert!(to.take_archive(ID, &all).is_ok());
    }

    #[test]
    fn another_device_goes_on_where_this_one_was() {
        let (_from_dir, from) = used_device();
        let (_to_dir, to) = device();

        let found = open(&to, archive_of(&from));
        assert_eq!(
            (found.identities, found.keys),
            (Some((1, 1)), keys(1, 1, 0))
        );
        assert_eq!((found.merged.contacts, found.merged.sent), (1, 1));
        let taken = to.take_archive(ID, &ALL()).unwrap();
        assert_eq!((taken.identities, taken.keys), (1, 1));
        assert_eq!(taken.merged, found.merged);

        assert_eq!(signing_keys(&to), signing_keys(&from));
        let gateway = to.provider_manager().active().unwrap().unwrap();
        assert!(gateway.has_key);
        let conn = to.db().get().unwrap();
        // The record is of the identity that came with it.
        let record = &sent::list_all(&conn).unwrap()[0];
        let identity = to.identity_projections().unwrap().remove(0);
        assert_eq!(record.identity_id.as_deref(), Some(&*identity.identity_id));
        // The publication is on the account of the key that is here now.
        let gateway = to.provider_manager().get_row(&gateway.id).unwrap();
        let publication = publications::get(&conn, "one").unwrap().unwrap();
        let account = provider_fingerprint(&gateway);
        assert_eq!(publication.provider_fingerprint, account);

        // The second time there is nothing left to take.
        let again = open(&to, archive_of(&from));
        assert_eq!(
            (again.identities, again.keys),
            (Some((1, 0)), keys(1, 0, 0))
        );
        let taken = to.take_archive(ID, &ALL()).unwrap();
        assert_eq!((taken.identities, taken.keys), (0, 0));
        assert_eq!(taken.merged.contacts + taken.merged.sent, 0);
        assert_eq!(signing_keys(&to).len(), 1);
    }

    #[test]
    fn what_is_secret_comes_only_if_it_is_wanted() {
        let (_from_dir, from) = used_device();
        let (_to_dir, to) = app_state();
        open(&to, archive_of(&from));
        // The rest needs no vault.
        let taken = to.take_archive(ID, &Wanted::default()).unwrap();
        assert_eq!((taken.identities, taken.keys), (0, 0));
        assert_eq!(taken.merged.sent, 1);
        assert!(!to.provider_manager().active().unwrap().unwrap().has_key);
        assert!(signing_keys(&to).is_empty());

        let (without, _) = from.archive_contents(|| Ok(None), false).unwrap();
        assert!(without.secrets.identities.is_none() && without.secrets.keys.is_none());
        let found = open(&to, without);
        assert_eq!((found.identities, found.keys), (None, None));
    }

    #[test]
    fn a_closed_vault_gets_nothing_and_the_archive_stays_for_when_it_is_open() {
        let (_from_dir, from) = used_device();
        let (_to_dir, to) = app_state();
        let found = open(&to, archive_of(&from));
        let refused = to.take_archive(ID, &ALL());
        assert_eq!(code(refused), IpcErrorCode::Locked);
        unlock(&to);
        // It can be looked at anew, and is taken over as it is seen then.
        assert_eq!(to.compare_archive(ID).unwrap().keys, found.keys);
        let taken = to.take_archive(ID, &ALL()).unwrap();
        assert_eq!((taken.identities, taken.keys, taken.merged.sent), (1, 1, 1));
        let gone = to.compare_archive(ID);
        assert_eq!(code(gone), IpcErrorCode::Cancelled);
    }

    #[test]
    fn a_lock_and_the_user_put_an_archive_away() {
        let (_from_dir, from) = used_device();
        let (_to_dir, to) = device();
        let closing: [fn(&AppState); 3] = [
            |state| {
                state.lock_session();
            },
            |state| state.close_archive(ID),
            AppState::forget_page,
        ];
        for close in closing {
            // One that is open.
            open(&to, archive_of(&from));
            close(&to);
            let gone = to.take_archive(ID, &Wanted::default());
            assert_eq!(code(gone), IpcErrorCode::Cancelled);
            // And one that is only being opened.
            to.begin_archive(ID.to_string());
            close(&to);
            let late = to.hold_archive(ID, archive_of(&from));
            assert_eq!(code(late), IpcErrorCode::Cancelled);
        }
        // Of two that are opened at once, the later one is wanted, and nothing that is said of
        // the first touches it.
        to.begin_archive("first".to_string());
        to.begin_archive(ID.to_string());
        to.hold_archive(ID, archive_of(&from)).unwrap();
        let late = to.hold_archive("first", archive_of(&from));
        assert_eq!(code(late), IpcErrorCode::Cancelled);
        to.close_archive("first");
        assert!(to.take_archive(ID, &Wanted::default()).is_ok());
        // And it is taken over once.
        let again = to.take_archive(ID, &Wanted::default());
        assert_eq!(code(again), IpcErrorCode::Cancelled);
    }

    #[test]
    fn a_gateway_with_another_key_here_is_another_account() {
        let (_from_dir, from) = used_device();
        for (key, has_come) in [(&b"the-key"[..], false), (b"another-key", true)] {
            let (_to_dir, to) = device();
            add_active_gateway(&to, "here");
            to.set_provider_key("here", key).unwrap();
            let found = open(&to, archive_of(&from));
            assert_eq!(found.merged.gateways[0].is_new, has_come);
            assert_eq!(found.keys, keys(1, u32::from(has_come), 0));
            to.take_archive(ID, &ALL()).unwrap();

            let conn = to.db().get().unwrap();
            assert_eq!(
                providers::list(&conn).unwrap().len(),
                1 + usize::from(has_come)
            );
            // Its publication goes on with the account it was begun with, in either case.
            let publication = publications::get(&conn, "one").unwrap().unwrap();
            let manager = to.provider_manager();
            let gateway = manager.get_row(&publication.provider_id).unwrap();
            assert_eq!(gateway.id == "here", !has_come);
            assert_eq!(*manager.resolve_key(&gateway).unwrap().unwrap(), "the-key");
            let account = provider_fingerprint(&gateway);
            assert_eq!(publication.provider_fingerprint, account);
        }
    }

    #[test]
    fn a_key_that_is_here_is_not_replaced_and_leads_to_no_publication_of_another() {
        let (_from_dir, from) = used_device();
        let (_to_dir, to) = device();
        open(&to, archive_of(&from));
        to.take_archive(ID, &ALL()).unwrap();
        // The same gateway, by its id, with another key by now.
        crate::publish::control::give_up(&to, "one").unwrap();
        to.set_provider_key("p1", b"a-later-key").unwrap();
        let conn = to.db().get().unwrap();
        conn.execute("DELETE FROM publication", []).unwrap();
        drop(conn);

        let found = open(&to, archive_of(&from));
        assert_eq!(found.keys, keys(1, 0, 1));
        to.take_archive(ID, &ALL()).unwrap();
        let gateway = to.provider_manager().get_row("p1").unwrap();
        assert_eq!(*to.key_of_gateway(&gateway).unwrap(), "a-later-key");
        let conn = to.db().get().unwrap();
        let publication = publications::get(&conn, "one").unwrap().unwrap();
        let account = provider_fingerprint(&gateway);
        assert_ne!(publication.provider_fingerprint, account);
    }

    #[test]
    fn a_key_that_is_gone_from_the_keychain_is_named_and_comes_back_with_an_archive() {
        let (_dir, state) = used_device();
        let whole = archive_of(&state);
        // As after a new installation of the system.
        let conn = state.db().get().unwrap();
        conn.execute("UPDATE provider SET api_key_ref = 'no such entry'", [])
            .unwrap();
        drop(conn);
        let (archived, without_key) = state.archive_contents(|| Ok(None), true).unwrap();
        assert_eq!(without_key, [name_of_p1()]);
        assert_eq!(archived.secrets.keys.map(|keys| keys.len()), Some(0));

        let found = open(&state, whole);
        assert_eq!(found.keys, keys(1, 1, 0));
        let taken = state.take_archive(ID, &ALL()).unwrap();
        assert_eq!((taken.keys, taken.without_key), (1, Vec::new()));
        let gateway = state.provider_manager().get_row("p1").unwrap();
        assert_eq!(*state.key_of_gateway(&gateway).unwrap(), "the-key");
    }

    /// Whoever is told that nothing is missing does not open the vault for it.
    #[test]
    fn what_is_missing_is_told_while_the_vault_is_locked() {
        let (_dir, state) = used_device();
        let whole = archive_of(&state);
        let again = archive_of(&state);
        state.lock_session();
        assert_eq!(open(&state, whole).keys, keys(1, 0, 0));
        let conn = state.db().get().unwrap();
        conn.execute("UPDATE provider SET api_key_ref = 'no such entry'", [])
            .unwrap();
        drop(conn);
        assert_eq!(open(&state, again).keys, keys(1, 1, 0));
    }

    /// The database still knows the identities of a vault that was set aside.
    #[test]
    fn an_identity_is_here_when_it_is_in_the_vault() {
        let (_from_dir, from) = used_device();
        let (_dir, state) = app_state();
        let conn = state.db().get().unwrap();
        crate::db::identities::reconcile(&conn, &from.identity_projections().unwrap()).unwrap();
        drop(conn);
        let found = open(&state, archive_of(&from));
        assert_eq!(found.identities, Some((1, 1)));
    }

    /// The vault was locked while they were being taken over, and opened again.
    #[test]
    fn after_a_lock_no_identity_is_written() {
        let (_from_dir, from) = used_device();
        let (_dir, state) = device();
        let mut contents = archive_of(&from);
        let before = state.unlock_generation();
        state.lock_session();
        unlock_again(&state);
        let taken = state.take(&mut contents, &ALL(), before);
        assert_eq!(code(taken), IpcErrorCode::Locked);
        assert!(signing_keys(&state).is_empty());
    }

    #[test]
    fn after_a_lock_no_key_is_written() {
        let (_dir, state) = device();
        add_active_gateway(&state, "p1");
        let before = state.unlock_generation();
        state.lock_session();
        for reopen in [false, true] {
            if reopen {
                unlock_again(&state);
            }
            let given = state.give_key("p1", b"the-key", before);
            assert_eq!(code(given), IpcErrorCode::Locked);
            let gateway = state.provider_manager().get_row("p1").unwrap();
            assert_eq!(gateway.api_key_ref, None);
        }
        assert!(state
            .give_key("p1", b"the-key", state.unlock_generation())
            .unwrap());
    }

    #[test]
    fn a_lock_does_not_wait_for_an_archive_that_is_being_made() {
        let (_dir, state) = used_device();
        // One that is waited for would wait for the lock in turn, and neither would end.
        let (told, hears) = std::sync::mpsc::channel();
        std::thread::scope(|scope| {
            scope.spawn(|| {
                for _ in 0..50 {
                    let _ = state.archive_contents(|| Ok(None), true);
                }
                told.send(()).unwrap();
            });
            for _ in 0..50 {
                state.lock_session();
                std::thread::yield_now();
            }
            hears
                .recv_timeout(std::time::Duration::from_secs(20))
                .unwrap();
        });
    }
}
