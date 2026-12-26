//! All the secrets of the app in one item of a store that asks the user for each.
//!
//! To the keychain of macOS every version of the app is another app, for it knows one
//! without a certificate by its exact bytes. After an update the system asks the user for
//! every item that the version before has made. So there is one: whoever answers once has
//! answered for all.
//!
//! For the same reason the item is read once, when a secret is needed first, and what was in
//! it stays in memory until the app ends, also while the vault is locked. It is written as a
//! whole and in its place, so that a write that fails leaves the one there was.
//!
//! A user who says no is not asked again until they want to be
//! ([`KeychainStore::ask_again`]). Until then nothing is known to be there or not to be
//! there, and nothing is written.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use serde::{Serialize, Serializer};
use zeroize::Zeroizing;

use super::KeychainStore;
use crate::vault::errors::VaultError;

/// Where the item is.
pub trait Place: Send {
    /// What is in the item, or `None` if there is no item yet.
    ///
    /// # Errors
    ///
    /// [`VaultError::KeychainUnavailable`] if it cannot be told.
    fn read(&mut self) -> Result<Option<Zeroizing<Vec<u8>>>, VaultError>;

    /// Have `bytes` in the item from now on. It comes after a [`read`](Self::read) that
    /// succeeded.
    ///
    /// # Errors
    ///
    /// [`VaultError::KeychainUnavailable`] if that is not possible. The item is then as it was.
    fn write(&mut self, bytes: &[u8]) -> Result<(), VaultError>;
}

/// The store that keeps everything in one item.
pub struct OneItem<P> {
    /// Held while the user is asked: one question at a time, and its answer is for everybody
    /// who waits.
    held: Mutex<Held<P>>,
    /// How many times the user has wanted to be asked again.
    wishes: AtomicU64,
}

struct Held<P> {
    place: P,
    /// What is in the item, once it was read.
    secrets: Option<Secrets>,
    /// How many wishes to be asked again there were when the answer was no. One that came
    /// while the question was open is answered with it.
    refused_after: Option<u64>,
}

impl<P: Place> OneItem<P> {
    /// The store over the item in `place`. Nothing is read yet.
    pub fn new(place: P) -> Self {
        Self {
            held: Mutex::new(Held {
                place,
                secrets: None,
                refused_after: None,
            }),
            wishes: AtomicU64::new(0),
        }
    }

    /// What is held is replaced as a whole, so whoever panicked with it left it sound.
    fn held(&self) -> MutexGuard<'_, Held<P>> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Have `ask` do something with the item, unless the user has said no.
    fn ask<T>(
        &self,
        held: &mut Held<P>,
        ask: impl FnOnce(&mut P) -> Result<T, VaultError>,
    ) -> Result<T, VaultError> {
        if held.refused_after == Some(self.wishes.load(Ordering::SeqCst)) {
            return Err(VaultError::KeychainUnavailable);
        }
        let answer = ask(&mut held.place);
        held.refused_after = match answer {
            Ok(_) => None,
            Err(_) => Some(self.wishes.load(Ordering::SeqCst)),
        };
        answer
    }

    /// What is in the item, which is read if it was not yet.
    fn secrets<'a>(&self, held: &'a mut Held<P>) -> Result<&'a Secrets, VaultError> {
        if held.secrets.is_none() {
            let read = self.ask(held, |place| match place.read()? {
                Some(bytes) => Secrets::decode(&bytes),
                None => Ok(Secrets::default()),
            })?;
            held.secrets = Some(read);
        }
        held.secrets.as_ref().ok_or(VaultError::KeychainUnavailable)
    }
}

impl<P: Place> KeychainStore for OneItem<P> {
    fn set_secret(&self, service: &str, user: &str, secret: &[u8]) -> Result<(), VaultError> {
        let mut held = self.held();
        let mut next = self.secrets(&mut held)?.clone();
        next.put(service, user, secret);
        let bytes = next.encode()?;
        self.ask(&mut held, |place| place.write(&bytes))?;
        held.secrets = Some(next);
        Ok(())
    }

    fn get_secret(
        &self,
        service: &str,
        user: &str,
    ) -> Result<Option<Zeroizing<Vec<u8>>>, VaultError> {
        let mut held = self.held();
        Ok(self.secrets(&mut held)?.get(service, user).cloned())
    }

    fn delete_credential(&self, service: &str, user: &str) -> Result<(), VaultError> {
        let mut held = self.held();
        let secrets = self.secrets(&mut held)?;
        if secrets.get(service, user).is_none() {
            return Ok(());
        }
        let mut next = secrets.clone();
        next.remove(service, user);
        let bytes = next.encode()?;
        self.ask(&mut held, |place| place.write(&bytes))?;
        held.secrets = Some(next);
        Ok(())
    }

    fn ask_again(&self) {
        self.wishes.fetch_add(1, Ordering::SeqCst);
    }
}

/// What is in the item: every secret by its service and user. One that this version does
/// not know, from a later one, is kept as it is.
#[derive(Clone, Default)]
struct Secrets(BTreeMap<String, Zeroizing<Vec<u8>>>);

impl Secrets {
    /// Neither a service nor a user has a NUL in it.
    fn name(service: &str, user: &str) -> String {
        format!("{service}\u{0}{user}")
    }

    fn get(&self, service: &str, user: &str) -> Option<&Zeroizing<Vec<u8>>> {
        self.0.get(&Self::name(service, user))
    }

    fn put(&mut self, service: &str, user: &str, secret: &[u8]) {
        let secret = Zeroizing::new(secret.to_vec());
        self.0.insert(Self::name(service, user), secret);
    }

    fn remove(&mut self, service: &str, user: &str) {
        self.0.remove(&Self::name(service, user));
    }

    /// As the item has them: a JSON object of names and hexadecimal numbers.
    fn encode(&self) -> Result<Zeroizing<Vec<u8>>, VaultError> {
        // Room for everything from the start: a buffer that grows leaves its content behind.
        // A NUL takes six characters, and nothing else in a name takes more.
        let room = |(name, secret): (&String, &Zeroizing<Vec<u8>>)| {
            6 * name.len() + 2 * secret.len() + "\"\":\"\",".len()
        };
        let room = "{}".len() + self.0.iter().map(room).sum::<usize>();
        let mut bytes = Zeroizing::new(Vec::with_capacity(room));
        let secrets = self.0.iter().map(|(name, secret)| (name, Hex(secret)));
        let mut writer = serde_json::Serializer::new(&mut *bytes);
        writer
            .collect_map(secrets)
            .map_err(|_| VaultError::KeychainUnavailable)?;
        debug_assert!(bytes.len() <= room);
        Ok(bytes)
    }

    /// Anything else than what [`encode`](Self::encode) writes is an error, and not nothing:
    /// what cannot be read is not written over.
    fn decode(bytes: &[u8]) -> Result<Self, VaultError> {
        let damaged = || {
            eprintln!("what the app has kept in the system keychain is damaged");
            VaultError::KeychainUnavailable
        };
        let secrets: BTreeMap<String, &str> =
            serde_json::from_slice(bytes).map_err(|_| damaged())?;
        let secrets = secrets.into_iter().map(|(name, secret)| {
            let secret = cardanowall::hex::decode(secret).map_err(|_| damaged())?;
            Ok((name, Zeroizing::new(secret)))
        });
        secrets.collect::<Result<_, _>>().map(Self)
    }
}

/// Written as a hexadecimal number, without a copy of it on the way.
struct Hex<'a>(&'a [u8]);

impl std::fmt::Display for Hex<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.iter().try_for_each(|byte| write!(f, "{byte:02x}"))
    }
}

impl Serialize for Hex<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

/// A place for tests. Clones are the same place, so a test can look into the one it gave
/// away, and be the user who is asked.
#[cfg(test)]
#[derive(Clone, Default)]
pub(crate) struct MockPlace(std::sync::Arc<Mutex<Asked>>);

#[cfg(test)]
#[derive(Default)]
struct Asked {
    item: Option<Vec<u8>>,
    says_no: bool,
    reads: usize,
    writes: usize,
}

#[cfg(test)]
impl MockPlace {
    /// Let the app in or not from now on.
    pub(crate) fn let_in(&self, is_let_in: bool) {
        self.0.lock().unwrap().says_no = !is_let_in;
    }

    /// What is in the item.
    pub(crate) fn item(&self) -> Option<Vec<u8>> {
        self.0.lock().unwrap().item.clone()
    }

    /// How many times it was asked to be read, and to be written.
    pub(crate) fn asked(&self) -> (usize, usize) {
        let asked = self.0.lock().unwrap();
        (asked.reads, asked.writes)
    }
}

#[cfg(test)]
impl Place for MockPlace {
    fn read(&mut self) -> Result<Option<Zeroizing<Vec<u8>>>, VaultError> {
        let mut asked = self.0.lock().unwrap();
        asked.reads += 1;
        match asked.says_no {
            true => Err(VaultError::KeychainUnavailable),
            false => Ok(asked.item.clone().map(Zeroizing::new)),
        }
    }

    fn write(&mut self, bytes: &[u8]) -> Result<(), VaultError> {
        let mut asked = self.0.lock().unwrap();
        asked.writes += 1;
        if asked.says_no {
            return Err(VaultError::KeychainUnavailable);
        }
        asked.item = Some(bytes.to_vec());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const UNAVAILABLE: VaultError = VaultError::KeychainUnavailable;

    fn value(store: &impl KeychainStore, user: &str) -> Result<Option<Vec<u8>>, VaultError> {
        let found = store.get_secret("svc", user)?;
        Ok(found.map(|secret| secret.to_vec()))
    }

    /// A place with an item in it, made by an earlier run.
    fn place_with(secrets: &[(&str, &[u8])]) -> MockPlace {
        let place = MockPlace::default();
        let store = OneItem::new(place.clone());
        for (user, secret) in secrets {
            store.set_secret("svc", user, secret).unwrap();
        }
        place.0.lock().unwrap().reads = 0;
        place.0.lock().unwrap().writes = 0;
        place
    }

    #[test]
    fn every_secret_is_in_one_item_that_a_run_reads_once() {
        let place = MockPlace::default();
        let store = OneItem::new(place.clone());
        assert_eq!(value(&store, "a"), Ok(None));
        store.set_secret("svc", "a", &[0x00, 0x0a, 0xff]).unwrap();
        store.set_secret("svc", "b", &[]).unwrap();
        store.set_secret("another", "a", &[1]).unwrap();
        store.set_secret("svc", "a", &[2]).unwrap();
        store.delete_credential("another", "a").unwrap();
        assert_eq!(value(&store, "a"), Ok(Some(vec![2])));
        assert_eq!(place.asked(), (1, 5));

        // The next run finds all of it.
        let store = OneItem::new(place.clone());
        assert_eq!(place.asked().0, 1);
        assert_eq!(value(&store, "a"), Ok(Some(vec![2])));
        assert_eq!(value(&store, "b"), Ok(Some(vec![])));
        assert_eq!(store.get_secret("another", "a").unwrap(), None);
        assert_eq!(place.asked(), (2, 5));
    }

    #[test]
    fn to_delete_what_is_not_there_writes_nothing() {
        let place = place_with(&[("a", &[1])]);
        let store = OneItem::new(place.clone());
        store.delete_credential("svc", "b").unwrap();
        assert_eq!(place.asked(), (1, 0));
    }

    #[test]
    fn a_refusal_is_not_taken_for_an_empty_item() {
        let place = place_with(&[("a", &[1])]);
        let before = place.item();
        let store = OneItem::new(place.clone());
        place.let_in(false);
        assert_eq!(value(&store, "a"), Err(UNAVAILABLE));
        // Also when the system would let it in by now: nobody has asked it to.
        place.let_in(true);
        assert_eq!(value(&store, "a"), Err(UNAVAILABLE));
        assert_eq!(store.set_secret("svc", "b", &[2]), Err(UNAVAILABLE));
        assert_eq!(store.delete_credential("svc", "a"), Err(UNAVAILABLE));
        assert_eq!(place.item(), before);
        assert_eq!(place.asked(), (1, 0));
    }

    #[test]
    fn the_user_is_asked_again_only_when_they_want_to_be() {
        let place = place_with(&[("a", &[1])]);
        let store = OneItem::new(place.clone());
        place.let_in(false);
        assert_eq!(value(&store, "a"), Err(UNAVAILABLE));
        store.ask_again();
        assert_eq!(value(&store, "a"), Err(UNAVAILABLE));
        assert_eq!(value(&store, "a"), Err(UNAVAILABLE));
        assert_eq!(place.asked(), (2, 0));

        place.let_in(true);
        store.ask_again();
        assert_eq!(value(&store, "a"), Ok(Some(vec![1])));
        // Once it is read there is nothing to ask for.
        store.ask_again();
        assert_eq!(value(&store, "a"), Ok(Some(vec![1])));
        assert_eq!(place.asked(), (3, 0));
    }

    /// The user may click on a button of the app while the question of the system is open.
    #[test]
    fn a_wish_to_be_asked_is_answered_by_the_question_that_is_open() {
        struct Impatient(MockPlace, std::sync::Weak<OneItem<Impatient>>);
        impl Place for Impatient {
            fn read(&mut self) -> Result<Option<Zeroizing<Vec<u8>>>, VaultError> {
                self.1.upgrade().unwrap().ask_again();
                self.0.read()
            }
            fn write(&mut self, bytes: &[u8]) -> Result<(), VaultError> {
                self.0.write(bytes)
            }
        }
        let place = place_with(&[("a", &[1])]);
        place.let_in(false);
        let store = std::sync::Arc::new_cyclic(|store| {
            OneItem::new(Impatient(place.clone(), store.clone()))
        });
        assert_eq!(value(&*store, "a"), Err(UNAVAILABLE));
        assert_eq!(value(&*store, "a"), Err(UNAVAILABLE));
        assert_eq!(place.asked(), (1, 0));
    }

    #[test]
    fn a_write_that_fails_changes_nothing() {
        let place = place_with(&[("a", &[1])]);
        let before = place.item();
        let store = OneItem::new(place.clone());
        assert_eq!(value(&store, "a"), Ok(Some(vec![1])));
        place.let_in(false);
        assert_eq!(store.set_secret("svc", "a", &[2]), Err(UNAVAILABLE));
        assert_eq!(value(&store, "a"), Ok(Some(vec![1])));
        // What was read is still had, and nobody is asked with every further write.
        assert_eq!(store.delete_credential("svc", "a"), Err(UNAVAILABLE));
        assert_eq!(value(&store, "a"), Ok(Some(vec![1])));
        assert_eq!(place.item(), before);
        assert_eq!(place.asked(), (1, 1));

        place.let_in(true);
        store.ask_again();
        store.set_secret("svc", "a", &[2]).unwrap();
        assert_eq!(value(&OneItem::new(place), "a"), Ok(Some(vec![2])));
    }

    #[test]
    fn an_item_that_makes_no_sense_is_left_as_it_is() {
        for damaged in ["", "{", "[]", r#"{"a":1}"#, r#"{"a":"0"}"#, r#"{"a":"xy"}"#] {
            let place = MockPlace::default();
            place.0.lock().unwrap().item = Some(damaged.into());
            let store = OneItem::new(place.clone());
            for _ in 0..2 {
                assert_eq!(value(&store, "a"), Err(UNAVAILABLE), "{damaged}");
                assert_eq!(store.set_secret("svc", "a", &[1]), Err(UNAVAILABLE));
                assert_eq!(store.delete_credential("svc", "a"), Err(UNAVAILABLE));
                store.ask_again();
            }
            assert_eq!(place.item(), Some(damaged.into()));
        }
    }

    #[test]
    fn those_who_write_at_once_do_not_lose_what_the_others_wrote() {
        let place = MockPlace::default();
        let store = OneItem::new(place.clone());
        std::thread::scope(|threads| {
            for user in 0..8_u8 {
                let store = &store;
                threads.spawn(move || store.set_secret("svc", &user.to_string(), &[user]));
            }
        });
        let store = OneItem::new(place);
        for user in 0..8_u8 {
            assert_eq!(value(&store, &user.to_string()), Ok(Some(vec![user])));
        }
    }
}
