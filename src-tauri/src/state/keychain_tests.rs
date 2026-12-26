//! What the app does with a keychain that has everything in one item and asks the user for
//! it: once, and without taking a no for anything else.

use std::path::Path;
use std::sync::{Arc, Mutex};

use tempfile::TempDir;

use super::testing::{add_active_gateway, app_state_at};
use super::AppState;
use crate::provider::NoKey;
use crate::secret::SecretInput;
use crate::vault::errors::VaultError;
use crate::vault::format::vault_path;
use crate::vault::keychain::one_item::{MockPlace, OneItem};
use crate::vault::keychain::MockKeychain;
use crate::vault::protection::UnlockMode;
use crate::vault::VaultManager;

const GATEWAYS: [&str; 2] = ["one", "another"];

fn passphrase() -> SecretInput {
    SecretInput::new("correct horse battery staple".to_string())
}

fn start(folder: &Path, place: &MockPlace) -> AppState {
    app_state_at(folder, Arc::new(OneItem::new(place.clone())))
}

/// What the version before has left: a vault that opens with `mode`, with an identity in it,
/// and the keys of two gateways.
fn left_by_the_version_before(mode: UnlockMode) -> (TempDir, MockPlace) {
    let folder = TempDir::new().unwrap();
    let place = MockPlace::default();
    let state = start(folder.path(), &place);
    assert!(state.create_vault(mode, Some(&passphrase()), 0).unwrap());
    let added =
        state.change_vault(|vault, session| vault.generate_identity(session, "a".to_string()));
    added.unwrap();
    for id in GATEWAYS {
        add_active_gateway(&state, id);
        let key = format!("key-of-{id}");
        state
            .provider_manager()
            .set_key(id, key.as_bytes())
            .unwrap();
    }
    (folder, place)
}

/// The keys of the gateways, as whoever needs one gets it.
fn keys(state: &AppState) -> Vec<Result<String, NoKey>> {
    let keys = GATEWAYS.map(|id| {
        let gateway = state.provider_manager().get_row(id).unwrap();
        let key = state.key_of_gateway(&gateway);
        key.map(|key| key.to_string())
    });
    keys.into()
}

fn all_keys() -> Vec<Result<String, NoKey>> {
    let keys = GATEWAYS.map(|id| Ok(format!("key-of-{id}")));
    keys.into()
}

fn by_passphrase(state: &AppState) -> Result<bool, VaultError> {
    state.go_live(state.unlock_generation(), |vault| {
        vault.unlock_passphrase(&passphrase())
    })
}

fn by_keychain(state: &AppState) -> Result<bool, VaultError> {
    state.go_live(state.unlock_generation(), VaultManager::unlock_keychain)
}

#[test]
fn a_start_reads_the_keychain_once_for_everything() {
    let (folder, place) = left_by_the_version_before(UnlockMode::Keychain);
    let (reads, writes) = place.asked();
    let state = start(folder.path(), &place);
    assert_eq!(by_keychain(&state), Ok(true));
    assert_eq!(keys(&state), all_keys());
    // Also after a lock, which has the app forget the keys.
    state.lock_session();
    assert_eq!(by_keychain(&state), Ok(true));
    assert_eq!(keys(&state), all_keys());
    assert_eq!(place.asked(), (reads + 1, writes));
}

#[test]
fn a_user_who_says_no_loses_nothing_and_can_say_yes_later() {
    let (folder, place) = left_by_the_version_before(UnlockMode::Passphrase);
    let kept = place.item();
    let (reads, writes) = place.asked();
    place.let_in(false);
    let state = start(folder.path(), &place);
    let told = Arc::new(Mutex::new(Vec::new()));
    let tell = Arc::clone(&told);
    let gateways = state.provider_manager();
    gateways.tell_when_keys_are_withheld(move |are_they| tell.lock().unwrap().push(are_they));

    // The vault opens, for a passphrase needs no keychain. Nobody takes it for an older one.
    assert_eq!(by_passphrase(&state), Ok(true));
    assert_eq!(state.status().identity_count, 1);
    // The keys are out of reach, which is not to say that there are none.
    assert_eq!(keys(&state), vec![Err(NoKey::Unavailable); 2]);
    for id in GATEWAYS {
        let gateway = gateways.get_row(id).unwrap();
        assert!(gateway.api_key_ref.is_some() && !gateways.has_lost_key(&gateway));
    }
    assert!(gateways.keys_are_withheld());
    gateways.remove_unused_keys();
    assert_eq!(place.item(), kept);
    // One question, whoever needed something.
    assert_eq!(place.asked(), (reads + 1, writes));

    place.let_in(true);
    assert_eq!(keys(&state), vec![Err(NoKey::Unavailable); 2]);
    state.keychain().ask_again();
    state.look_for_keys();
    assert!(!gateways.keys_are_withheld());
    assert_eq!(keys(&state), all_keys());
    assert_eq!(*told.lock().unwrap(), [true, false]);
    assert_eq!(place.item(), kept);
}

#[test]
fn a_vault_that_the_keychain_opens_too_stays_closed_until_the_user_opens_it() {
    let (folder, place) = left_by_the_version_before(UnlockMode::Both);
    let kept = place.item();
    place.let_in(false);
    let state = start(folder.path(), &place);
    assert_eq!(by_keychain(&state), Err(VaultError::KeychainUnavailable));
    // Whether it is the latest is not known, and nobody says that it is an older one.
    assert_eq!(by_passphrase(&state), Err(VaultError::RevisionUnknown));
    state.vault().accept(state.vault().refused().unwrap());
    assert_eq!(by_passphrase(&state), Ok(true));
    let added =
        state.change_vault(|vault, session| vault.generate_identity(session, "b".to_string()));
    added.unwrap();
    assert_eq!(place.item(), kept);

    // The next start, where they say yes.
    place.let_in(true);
    drop(state);
    let state = start(folder.path(), &place);
    assert_eq!(by_keychain(&state), Ok(true));
    assert_eq!(state.status().identity_count, 2);
    assert_eq!(keys(&state), all_keys());
}

#[test]
fn a_vault_that_turns_out_to_be_an_older_one_is_locked_until_the_user_takes_it() {
    // In the session that has it open, or at the next start.
    for is_started_again in [false, true] {
        let (folder, place) = left_by_the_version_before(UnlockMode::Passphrase);
        let file = vault_path(folder.path());
        let older = std::fs::read(&file).unwrap();
        let add = |state: &AppState, label: &str| {
            let label = label.to_string();
            let added =
                state.change_vault(|vault, session| vault.generate_identity(session, label));
            added.unwrap();
        };
        // The identities that the data has something about.
        let known = |state: &AppState| {
            let known = crate::db::identities::list(&state.db.get().unwrap());
            known.unwrap().len()
        };
        let mut state = start(folder.path(), &place);
        assert_eq!(by_passphrase(&state), Ok(true));
        add(&state, "lost");
        drop(state);
        std::fs::write(&file, older).unwrap();

        place.let_in(false);
        state = start(folder.path(), &place);
        assert_eq!(by_passphrase(&state), Ok(true));
        add(&state, "new");
        assert!(state.is_unlocked());
        // What belongs to the lost one is kept: it may be in the latest vault.
        assert_eq!((state.status().identity_count, known(&state)), (2, 3));

        place.let_in(true);
        if is_started_again {
            drop(state);
            state = start(folder.path(), &place);
        } else {
            state.keychain().ask_again();
            state.keep_vault().unwrap();
        }
        assert!(!state.is_unlocked());
        assert_eq!(by_passphrase(&state), Err(VaultError::RollbackDetected));
        assert_eq!(known(&state), 3);

        state.vault().accept(state.vault().refused().unwrap());
        assert_eq!(by_passphrase(&state), Ok(true));
        // What was done in it meanwhile is there, and nobody asks again.
        assert_eq!((state.status().identity_count, known(&state)), (2, 2));
        state.keep_vault().unwrap();
        state.lock_session();
        assert_eq!(by_passphrase(&state), Ok(true));
    }
}

/// On a system where every key is an item of its own.
fn with_an_item_for_each_key() -> (TempDir, MockKeychain, AppState) {
    let folder = TempDir::new().unwrap();
    let keychain = MockKeychain::new();
    let state = app_state_at(folder.path(), Arc::new(keychain.clone()));
    let created = state.create_vault(UnlockMode::Passphrase, Some(&passphrase()), 0);
    assert_eq!(created, Ok(true));
    for id in GATEWAYS {
        add_active_gateway(&state, id);
        let key = format!("key-of-{id}");
        let gateways = state.provider_manager();
        gateways.set_key(id, key.as_bytes()).unwrap();
    }
    (folder, keychain, state)
}

#[test]
fn that_a_key_is_known_already_does_not_hide_that_all_can_be_had_again() {
    let (_folder, keychain, state) = with_an_item_for_each_key();
    let gateways = state.provider_manager();
    let rows = state.gateways().unwrap();
    // The first of them is the known one.
    assert!(state.key_of_gateway(&rows[0]).is_ok());
    keychain.set_available(false);
    assert_eq!(state.key_of_gateway(&rows[1]), Err(NoKey::Unavailable));
    state.look_for_keys();
    assert!(gateways.keys_are_withheld());
    keychain.set_available(true);
    state.look_for_keys();
    assert!(!gateways.keys_are_withheld());
}

#[test]
fn a_key_that_is_read_while_the_vault_is_being_locked_is_forgotten_too() {
    let (_folder, keychain, state) = with_an_item_for_each_key();
    let gateways = state.provider_manager();
    let gateway = gateways.get_row(GATEWAYS[0]).unwrap();
    let got = state.while_open_since(state.unlock_generation(), || {
        state.lock_session();
        gateways.resolve_key(&gateway).unwrap()
    });
    assert!(got.is_none());
    keychain.set_available(false);
    assert!(gateways.resolve_key(&gateway).is_err());
    keychain.set_available(true);

    // But not what the next session has read meanwhile.
    assert_eq!(by_passphrase(&state), Ok(true));
    state.while_open_since(state.unlock_generation(), || {
        state.lock_session();
        assert_eq!(by_passphrase(&state), Ok(true));
        gateways.resolve_key(&gateway).unwrap();
    });
    keychain.set_available(false);
    assert!(gateways.resolve_key(&gateway).is_ok());
}

#[test]
fn an_archive_offers_the_keys_that_are_gone_from_the_keychain_also_after_a_no() {
    let (folder, place) = left_by_the_version_before(UnlockMode::Passphrase);
    let state = start(folder.path(), &place);
    assert_eq!(by_passphrase(&state), Ok(true));
    let (contents, _) = state.archive_contents(|| Ok(None), true).unwrap();
    drop(state);

    // The same data on another computer.
    let place = MockPlace::default();
    place.let_in(false);
    let state = start(folder.path(), &place);
    assert_eq!(by_passphrase(&state), Ok(true));
    place.let_in(true);
    state.begin_archive("archive".to_string());
    let keys = state.hold_archive("archive", contents).unwrap().keys;
    assert_eq!(keys.unwrap().new, 2);
}
