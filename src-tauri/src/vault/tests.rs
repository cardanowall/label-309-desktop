use std::path::Path;

use tempfile::TempDir;

use super::bundle::{MAX_IDENTITIES, MAX_LABEL_BYTES};
use super::format::{vault_path, VaultFile, FORMAT_VERSION, MAGIC, VAULT_FILE};
use super::keychain::MockKeychain;
use super::*;

const PASSPHRASE: &str = "correct horse battery staple";
const MODES: [UnlockMode; 3] = [
    UnlockMode::Passphrase,
    UnlockMode::Keychain,
    UnlockMode::Both,
];

fn secret(text: &str) -> SecretInput {
    SecretInput::new(text.to_string())
}

/// A data folder with a vault in it, or none yet, on a computer with a keychain.
struct Desk {
    folder: TempDir,
    keychain: MockKeychain,
    vault: VaultManager,
}

impl Desk {
    fn new() -> Self {
        let folder = TempDir::new().unwrap();
        let keychain = MockKeychain::new();
        let vault = VaultManager::new(folder.path().to_path_buf(), Arc::new(keychain.clone()));
        Self {
            folder,
            keychain,
            vault,
        }
    }

    /// With a vault that has the identities `labels`, and its open session.
    fn with(mode: UnlockMode, labels: &[&str]) -> (Self, UnlockedSession) {
        let desk = Self::new();
        let passphrase = mode.has_passphrase().then(|| secret(PASSPHRASE));
        let mut session = desk.in_use(desk.vault.create(mode, passphrase.as_ref()).unwrap());
        for label in labels {
            session = desk.add(&session, label);
        }
        (desk, session)
    }

    fn add(&self, session: &UnlockedSession, label: &str) -> UnlockedSession {
        let added = self.vault.generate_identity(session, label.to_string());
        self.in_use(added.unwrap().0)
    }

    fn change_protection(
        &self,
        session: &UnlockedSession,
        mode: UnlockMode,
        current: Option<&str>,
        new: Option<&str>,
    ) -> Result<UnlockedSession, VaultError> {
        let (current, new) = (current.map(secret), new.map(secret));
        let locks = self.vault.new_locks(mode)?;
        let changed =
            self.vault
                .change_protection(session, &locks, current.as_ref(), new.as_ref())?;
        Ok(self.in_use(changed))
    }

    fn by_passphrase(&self, passphrase: &str) -> Result<UnlockedSession, VaultError> {
        self.vault.unlock_passphrase(&secret(passphrase))
    }

    fn by_keychain(&self) -> Result<UnlockedSession, VaultError> {
        self.vault.unlock_keychain()
    }

    /// What becomes of a session that goes live.
    fn in_use(&self, session: UnlockedSession) -> UnlockedSession {
        match self.vault.note_in_use(&session.seen()) {
            Standing::Latest | Standing::Unknown => session,
            Standing::LatestUnwritten => self.in_use(self.vault.keep(&session).unwrap()),
            Standing::Older => panic!("an older one"),
        }
    }

    /// Open with `open` the vault that was refused just now for this `doubt`, once the
    /// user has said yes.
    fn accept(
        &self,
        doubt: Doubt,
        open: impl Fn() -> Result<UnlockedSession, VaultError>,
    ) -> UnlockedSession {
        let refused = self.vault.refused().unwrap();
        assert_eq!(refused.doubt, doubt);
        self.vault.accept(refused);
        self.in_use(open().unwrap())
    }

    fn file(&self) -> Vec<u8> {
        std::fs::read(self.path()).unwrap()
    }

    fn put(&self, bytes: &[u8]) {
        std::fs::write(self.path(), bytes).unwrap();
    }

    fn path(&self) -> PathBuf {
        vault_path(self.folder.path())
    }

    fn folders(&self) -> Vec<PathBuf> {
        let entries = std::fs::read_dir(self.folder.path()).unwrap();
        let paths = entries.map(|entry| entry.unwrap().path());
        paths.filter(|path| path.is_dir()).collect()
    }
}

/// Everything a session holds of the user's: ids, seeds, labels, dates, and which are
/// put away.
fn held(session: &UnlockedSession) -> Vec<(Uuid, [u8; 32], String, String, bool)> {
    let entries = session.entries();
    let parts = entries.iter().map(|e| {
        let label = e.label.to_string();
        (
            e.id,
            *e.seed.expose(),
            label,
            e.created_at.clone(),
            e.archived,
        )
    });
    parts.collect()
}

/// What `result` failed with.
fn failure<T>(result: Result<T, VaultError>) -> VaultError {
    result.err().expect("this has to fail")
}

#[test]
fn a_vault_opens_with_what_it_is_protected_by_and_nothing_else() {
    for mode in MODES {
        let (desk, session) = Desk::with(mode, &["Work", "Дом"]);
        assert_eq!(session.mode(), mode);
        let opened = [
            (mode.has_passphrase(), desk.by_passphrase(PASSPHRASE)),
            (mode.has_keychain(), desk.by_keychain()),
        ];
        for (opens, result) in opened {
            if opens {
                let again = result.unwrap();
                assert_eq!(held(&again), held(&session));
                assert_eq!(again.mode(), mode);
            } else {
                assert!(result.is_err(), "{mode:?}");
            }
        }
    }
    let (desk, _) = Desk::with(UnlockMode::Keychain, &[]);
    let refused = desk.by_passphrase(PASSPHRASE);
    assert_eq!(failure(refused), VaultError::WrongPassphrase);
    let (desk, _) = Desk::with(UnlockMode::Passphrase, &[]);
    assert_eq!(
        failure(desk.by_passphrase("not it, not it")),
        VaultError::WrongPassphrase
    );
    assert_eq!(failure(desk.by_keychain()), VaultError::PassphraseRequired);
}

#[test]
fn a_vault_is_never_created_over_another() {
    let (desk, _) = Desk::with(UnlockMode::Keychain, &["a"]);
    let whole = desk.file();
    for there in [whole, b"not a vault".to_vec(), Vec::new()] {
        desk.put(&there);
        let refused = desk.vault.create(UnlockMode::Keychain, None);
        assert_eq!(failure(refused), VaultError::VaultExists);
        assert_eq!(desk.file(), there);
    }
}

#[test]
fn a_vault_that_cannot_be_protected_as_asked_is_not_created() {
    let desk = Desk::new();
    for passphrase in [None, Some(secret("1234567")), Some(secret(""))] {
        for mode in [UnlockMode::Passphrase, UnlockMode::Both] {
            let refused = desk.vault.create(mode, passphrase.as_ref());
            assert_eq!(failure(refused), VaultError::PassphraseUnusable);
        }
    }
    desk.keychain.set_available(false);
    for mode in [UnlockMode::Keychain, UnlockMode::Both] {
        let refused = desk.vault.create(mode, Some(&secret(PASSPHRASE)));
        assert_eq!(failure(refused), VaultError::KeychainUnavailable);
    }
    assert!(!desk.path().exists());

    // A passphrase needs no keychain.
    let session = desk
        .vault
        .create(UnlockMode::Passphrase, Some(&secret(PASSPHRASE)))
        .unwrap();
    let session = desk.add(&session, "a");
    assert_eq!(
        held(&desk.by_passphrase(PASSPHRASE).unwrap()),
        held(&session)
    );
}

#[test]
fn on_another_computer_only_the_passphrase_opens_the_vault() {
    let (desk, session) = Desk::with(UnlockMode::Both, &["a"]);
    desk.keychain.clear();
    assert_eq!(failure(desk.by_keychain()), VaultError::DeviceKeyMissing);
    let moved = desk.by_passphrase(PASSPHRASE).unwrap();
    assert_eq!(held(&moved), held(&session));

    // It can be made to open by itself there too.
    let changed = desk.change_protection(&moved, UnlockMode::Both, Some(PASSPHRASE), None);
    assert_eq!(held(&changed.unwrap()), held(&session));
    assert_eq!(held(&desk.by_keychain().unwrap()), held(&session));
}

#[test]
fn while_the_keychain_does_not_work_the_passphrase_does() {
    let (desk, session) = Desk::with(UnlockMode::Both, &["a"]);
    desk.keychain.set_available(false);
    assert_eq!(failure(desk.by_keychain()), VaultError::KeychainUnavailable);
    // Whether it is the latest is known to the keychain, so the user is asked first.
    let refused = desk.by_passphrase(PASSPHRASE);
    assert_eq!(failure(refused), VaultError::RevisionUnknown);
    let opened = desk.accept(Doubt::Unknown, || desk.by_passphrase(PASSPHRASE));
    assert_eq!(held(&opened), held(&session));
    let changed = desk.add(&opened, "b");

    desk.keychain.set_available(true);
    assert_eq!(held(&desk.by_keychain().unwrap()), held(&changed));
}

#[test]
fn a_vault_changed_in_any_place_does_not_open() {
    let (desk, _) = Desk::with(UnlockMode::Keychain, &["a"]);
    let whole = desk.file();
    for at in 0..whole.len() {
        let mut changed = whole.clone();
        changed[at] ^= 0x20;
        desk.put(&changed);
        assert!(desk.by_keychain().is_err(), "with byte {at} changed");
    }
    desk.put(&whole);
    desk.by_keychain().unwrap();
}

#[test]
fn parts_of_two_writes_of_one_vault_do_not_make_a_third() {
    let (desk, session) = Desk::with(UnlockMode::Keychain, &["a"]);
    let parts = || VaultFile::decode(&desk.file()).unwrap();
    let (before, after) = (parts(), {
        desk.add(&session, "b");
        parts()
    });
    // The protection is the same in both.
    assert_eq!(before.protection, after.protection);
    let mixes = [
        VaultFile {
            body: before.body.clone(),
            ..after.clone()
        },
        VaultFile {
            contents: before.contents.clone(),
            ..after.clone()
        },
        VaultFile {
            contents: before.contents,
            body: before.body,
            ..after
        },
    ];
    for mix in mixes {
        desk.put(&mix.encode());
        assert_eq!(failure(desk.by_keychain()), VaultError::VaultCorrupt);
    }
}

#[test]
fn no_seed_or_label_is_readable_in_the_file() {
    let (desk, session) = Desk::with(UnlockMode::Keychain, &["a label to look for"]);
    let bytes = desk.file();
    let shows = |needle: &[u8]| bytes.windows(needle.len()).any(|part| part == needle);
    let (_, seed, label, ..) = held(&session).remove(0);
    assert!(!shows(&seed[..8]) && !shows(label.as_bytes()));
    // The public key is, which shows that this looks at the right thing.
    assert!(shows(&session.identities()[0].public().keys.ed25519));
}

#[test]
fn every_way_to_protect_a_vault_can_be_changed_to_every_other() {
    for from in MODES {
        for to in MODES {
            let (desk, session) = Desk::with(from, &["a"]);
            let before = held(&session);
            let current = from.has_passphrase().then_some(PASSPHRASE);
            let new = to.has_passphrase().then_some("another one, and long");
            let changed = desk.change_protection(&session, to, current, new).unwrap();
            assert_eq!((changed.mode(), held(&changed)), (to, before.clone()));

            assert_eq!(
                failure(desk.by_passphrase(PASSPHRASE)),
                VaultError::WrongPassphrase
            );
            if to.has_passphrase() {
                assert_eq!(
                    held(&desk.by_passphrase("another one, and long").unwrap()),
                    before
                );
            }
            if to.has_keychain() {
                assert_eq!(held(&desk.by_keychain().unwrap()), before);
            }
            // The key the vault had before is of no use any more. What stays beside the
            // new one is the revision.
            assert_eq!(desk.keychain.count(), 1 + usize::from(to.has_keychain()));
            // The vault goes on from there.
            let grown = desk.add(&changed, "b");
            assert_eq!(grown.identity_count(), 2);
        }
    }
}

#[test]
fn a_change_of_the_protection_takes_the_passphrase_there_is() {
    let (desk, session) = Desk::with(UnlockMode::Both, &["a"]);
    let whole = desk.file();
    let change = |mode, current: Option<&str>, new: Option<&str>| {
        desk.change_protection(&session, mode, current, new)
            .map(|_| ())
    };
    let new = Some("another one, and long");
    let refused = [
        (UnlockMode::Both, None, new, VaultError::PassphraseRequired),
        (
            UnlockMode::Keychain,
            None,
            None,
            VaultError::PassphraseRequired,
        ),
        (
            UnlockMode::Both,
            Some("not it, not it"),
            new,
            VaultError::WrongPassphrase,
        ),
        (
            UnlockMode::Keychain,
            Some("not it, not it"),
            None,
            VaultError::WrongPassphrase,
        ),
        (
            UnlockMode::Both,
            Some(PASSPHRASE),
            Some("short"),
            VaultError::PassphraseUnusable,
        ),
    ];
    for (mode, current, new, error) in refused {
        assert_eq!(change(mode, current, new), Err(error));
        assert_eq!(desk.file(), whole);
        desk.by_keychain().unwrap();
        // The new key that was there for it is not any more.
        assert_eq!(desk.keychain.count(), 2);
    }
    // Without a new one it stays.
    change(UnlockMode::Passphrase, Some(PASSPHRASE), None).unwrap();
    desk.by_passphrase(PASSPHRASE).unwrap();
}

#[test]
fn a_change_that_fails_leaves_the_vault_as_it_was() {
    let (desk, session) = Desk::with(UnlockMode::Both, &["a"]);
    let whole = desk.file();
    let change = || desk.change_protection(&session, UnlockMode::Both, Some(PASSPHRASE), None);

    desk.keychain.set_available(false);
    assert_eq!(failure(change()), VaultError::KeychainUnavailable);
    desk.keychain.set_available(true);

    // A folder in its place is something no file can replace.
    std::fs::remove_file(desk.path()).unwrap();
    std::fs::create_dir(desk.path()).unwrap();
    std::fs::write(desk.path().join("x"), b"x").unwrap();
    assert_eq!(failure(change()), VaultError::Io);
    let added = desk.vault.generate_identity(&session, "b".to_string());
    assert_eq!(failure(added), VaultError::Io);
    std::fs::remove_dir_all(desk.path()).unwrap();

    desk.put(&whole);
    assert_eq!(held(&desk.by_keychain().unwrap()), held(&session));
    assert_eq!(
        held(&desk.by_passphrase(PASSPHRASE).unwrap()),
        held(&session)
    );
    assert_eq!(desk.keychain.count(), 2);
}

#[test]
fn an_older_copy_opens_only_after_it_was_accepted() {
    for mode in MODES {
        let (desk, session) = Desk::with(mode, &["a"]);
        let ways: [(bool, &dyn Fn() -> _); 2] = [
            (mode.has_passphrase(), &|| desk.by_passphrase(PASSPHRASE)),
            (mode.has_keychain(), &|| desk.by_keychain()),
        ];
        for (_, open) in ways.into_iter().filter(|(opens, _)| *opens) {
            let older = desk.file();
            let session = desk.add(&session, "b");
            let newer = desk.file();
            desk.put(&older);
            assert_eq!(failure(open()), VaultError::RollbackDetected);
            let opened = desk.accept(Doubt::Older, open);
            assert_eq!(opened.identity_count(), 1);

            // From here on it is the one this device has seen.
            assert_eq!(open().unwrap().identity_count(), 1);
            desk.put(&newer);
            let opened = desk.in_use(open().unwrap());
            assert_eq!(held(&opened), held(&session));
            desk.put(&older);
            assert_eq!(failure(open()), VaultError::RollbackDetected);
            desk.in_use(desk.accept(Doubt::Older, open));
        }
    }
}

#[test]
fn only_the_copy_that_was_refused_is_accepted() {
    let (desk, session) = Desk::with(UnlockMode::Keychain, &[]);
    let oldest = desk.file();
    let session = desk.add(&session, "a");
    let older = desk.file();
    desk.add(&session, "b");

    desk.put(&older);
    assert_eq!(failure(desk.by_keychain()), VaultError::RollbackDetected);
    let refused = desk.vault.refused().unwrap();
    desk.put(&oldest);
    assert_eq!(failure(desk.by_keychain()), VaultError::RollbackDetected);
    // The user was asked about another one.
    desk.vault.accept(refused);
    assert_eq!(failure(desk.by_keychain()), VaultError::RollbackDetected);
}

#[test]
fn an_older_copy_is_told_by_the_locks_it_had_too() {
    let (desk, session) = Desk::with(UnlockMode::Passphrase, &["a"]);
    let older = desk.file();
    desk.change_protection(&session, UnlockMode::Both, Some(PASSPHRASE), None)
        .unwrap();
    desk.put(&older);
    let refused = desk.by_passphrase(PASSPHRASE);
    assert_eq!(failure(refused), VaultError::RollbackDetected);
}

#[test]
fn a_device_that_has_not_seen_the_vault_opens_it_as_it_is() {
    let (desk, _) = Desk::with(UnlockMode::Passphrase, &["a"]);
    let another = Desk::new();
    another.put(&desk.file());
    assert_eq!(held(&another.by_passphrase(PASSPHRASE).unwrap()).len(), 1);
    assert_eq!(another.vault.refused(), None);
}

/// A passphrase alone needs no keychain, and may be there because there is none. What the
/// keychain knows is not lost with that.
#[test]
fn an_older_copy_that_opened_without_the_keychain_is_told_once_the_keychain_answers() {
    // As many changes as were lost, one less, and one more.
    for changes in 0..3 {
        let (desk, session) = Desk::with(UnlockMode::Passphrase, &["a"]);
        let older = desk.file();
        let latest = held(&desk.add(&session, "lost"));
        let latest_file = desk.file();
        desk.put(&older);

        desk.keychain.set_available(false);
        let mut session = desk.in_use(desk.by_passphrase(PASSPHRASE).unwrap());
        for _ in 0..changes {
            session = desk.add(&session, "new");
            // Whether or not the vault is locked and opened again in between.
            desk.by_passphrase(PASSPHRASE).unwrap();
        }
        desk.keychain.set_available(true);
        assert_eq!(desk.vault.note_in_use(&session.seen()), Standing::Older);
        let refused = desk.by_passphrase(PASSPHRASE);
        assert_eq!(failure(refused), VaultError::RollbackDetected);

        // The latest one is still the latest one.
        let changed = desk.file();
        desk.put(&latest_file);
        assert_eq!(held(&desk.by_passphrase(PASSPHRASE).unwrap()), latest);

        // The user can take the other one all the same, and is not asked again.
        desk.put(&changed);
        let refused = desk.by_passphrase(PASSPHRASE);
        assert_eq!(failure(refused), VaultError::RollbackDetected);
        let opened = desk.accept(Doubt::Older, || desk.by_passphrase(PASSPHRASE));
        assert_eq!(held(&opened), held(&session));
        assert!(desk.by_passphrase(PASSPHRASE).is_ok());
    }
}

#[test]
fn the_latest_copy_that_opened_without_the_keychain_is_noted_once_the_keychain_answers() {
    // In the session that has changed it, or in the next one.
    for is_opened_again in [false, true] {
        let (desk, _) = Desk::with(UnlockMode::Passphrase, &["a"]);
        desk.keychain.set_available(false);
        let session = desk.in_use(desk.by_passphrase(PASSPHRASE).unwrap());
        let before = desk.file();
        let mut session = desk.add(&session, "b");
        desk.keychain.set_available(true);
        if is_opened_again {
            session = desk.by_passphrase(PASSPHRASE).unwrap();
        }
        let session = desk.in_use(session);
        let latest = desk.file();
        desk.put(&before);
        let refused = desk.by_passphrase(PASSPHRASE);
        assert_eq!(failure(refused), VaultError::RollbackDetected);
        desk.put(&latest);
        let session = desk.add(&session, "c");
        assert_eq!(
            held(&desk.by_passphrase(PASSPHRASE).unwrap()),
            held(&session)
        );
    }
}

#[test]
fn a_key_that_was_out_of_reach_when_the_vault_was_opened_is_forgotten_with_its_lock() {
    // The keychain answers again before the lock is taken away, or only after that.
    for is_back_before in [true, false] {
        let (desk, _) = Desk::with(UnlockMode::Both, &["a"]);
        desk.keychain.set_available(false);
        let refused = desk.by_passphrase(PASSPHRASE);
        assert_eq!(failure(refused), VaultError::RevisionUnknown);
        let session = desk.accept(Doubt::Unknown, || desk.by_passphrase(PASSPHRASE));
        desk.keychain.set_available(is_back_before);
        let to = UnlockMode::Passphrase;
        let session = desk.change_protection(&session, to, Some(PASSPHRASE), None);
        desk.keychain.set_available(true);
        desk.in_use(session.unwrap());
        // Only the mark is left.
        assert_eq!(desk.keychain.count(), 1);
    }
}

/// The keychain may know the number of another file, which the user has given up for this one.
#[cfg(unix)]
#[test]
fn that_the_number_of_a_vault_is_known_does_not_make_it_outlive_a_power_cut() {
    use std::os::unix::fs::PermissionsExt;
    let (desk, session) = Desk::with(UnlockMode::Passphrase, &["a"]);
    let older = desk.file();
    let session = desk.add(&session, "lost");
    desk.add(&session, "lost too");
    desk.put(&older);
    desk.keychain.set_available(false);
    desk.add(&desk.by_passphrase(PASSPHRASE).unwrap(), "new");
    desk.keychain.set_available(true);

    let allow = |mode| {
        let to = std::fs::Permissions::from_mode(mode);
        std::fs::set_permissions(desk.folder.path(), to).unwrap();
    };
    allow(0o300);
    assert!(desk.by_passphrase(PASSPHRASE).is_err());
    let written = desk.accept(Doubt::Older, || desk.by_passphrase(PASSPHRASE));
    let reopened = desk.by_passphrase(PASSPHRASE);
    allow(0o700);
    assert!(!written.is_lasting());
    assert!(!reopened.unwrap().is_lasting());
}

/// A folder that cannot be opened cannot be told to reach the disk either, while files in
/// it are written all the same.
#[cfg(unix)]
#[test]
fn a_change_that_may_not_outlive_a_power_cut_is_not_followed_until_it_is_sure() {
    use std::os::unix::fs::PermissionsExt;
    let (desk, session) = Desk::with(UnlockMode::Both, &["a"]);
    let allow = |mode| {
        let to = std::fs::Permissions::from_mode(mode);
        std::fs::set_permissions(desk.folder.path(), to).unwrap();
    };
    let before = desk.file();

    allow(0o300);
    let changed = desk.change_protection(&session, UnlockMode::Both, Some(PASSPHRASE), None);
    let changed = desk.add(&changed.unwrap(), "b");
    allow(0o700);
    assert!(session.is_lasting() && !changed.is_lasting());
    assert_eq!(held(&desk.by_keychain().unwrap()), held(&changed));

    // Closed and opened again, the vault still says so: nobody has confirmed it since.
    allow(0o300);
    let reopened = desk.in_use(desk.by_keychain().unwrap());
    allow(0o700);
    assert!(!reopened.is_lasting());
    assert!(desk.by_keychain().unwrap().is_lasting());

    // What the power cut brings back opens as before.
    let after = desk.file();
    desk.put(&before);
    assert_eq!(held(&desk.by_keychain().unwrap()), held(&session));
    desk.put(&after);

    // To add again what is there already is how it is made sure of.
    let seed = held(&changed)[1].1;
    let (sure, _) = desk
        .vault
        .add_identity(&changed, &seed, String::new())
        .unwrap();
    let sure = desk.in_use(sure);
    assert!(sure.is_lasting());
    assert_eq!(held(&sure), held(&changed));
    assert_eq!(desk.file(), after);
    desk.put(&before);
    assert_eq!(failure(desk.by_keychain()), VaultError::DeviceKeyMissing);
    let refused = desk.by_passphrase(PASSPHRASE);
    assert_eq!(failure(refused), VaultError::RollbackDetected);
}

#[test]
fn a_session_does_not_write_over_a_vault_it_has_not_seen() {
    let (desk, session) = Desk::with(UnlockMode::Keychain, &["a"]);
    let before = desk.file();
    // Another session of the same vault.
    desk.add(&desk.by_keychain().unwrap(), "b");
    let theirs = desk.file();
    let mut later_version = before.clone();
    later_version[MAGIC.len() + 1] = u8::try_from(FORMAT_VERSION).unwrap() + 1;

    for there in [theirs, later_version] {
        desk.put(&there);
        let refused = desk.vault.generate_identity(&session, "c".to_string());
        assert_eq!(failure(refused), VaultError::ChangedOnDisk);
        let refused = desk.change_protection(&session, UnlockMode::Keychain, None, None);
        assert_eq!(failure(refused), VaultError::ChangedOnDisk);
        assert_eq!(desk.file(), there);
    }
}

#[test]
fn a_session_makes_a_damaged_or_missing_file_whole_again() {
    let (desk, mut session) = Desk::with(UnlockMode::Keychain, &["a"]);
    let seed = held(&session)[0].1;
    for damage in [Some(b"damaged".as_slice()), None] {
        let harm = || match damage {
            Some(bytes) => desk.put(bytes),
            None => std::fs::remove_file(desk.path()).unwrap(),
        };
        harm();
        session = desk.add(&session, "more");
        assert_eq!(held(&desk.by_keychain().unwrap()), held(&session));

        // Also when the session has all that is asked for: the file does not.
        harm();
        session = desk
            .vault
            .add_identity(&session, &seed, String::new())
            .unwrap()
            .0;
        assert_eq!(held(&desk.by_keychain().unwrap()), held(&session));
    }
    assert_eq!(session.identity_count(), 3);
    // The damaged ones are kept.
    let aside = desk.folders();
    assert_eq!(aside.len(), 2);
    for folder in aside {
        assert_eq!(std::fs::read(folder.join(VAULT_FILE)).unwrap(), b"damaged");
    }
}

/// The seal at its place says which write the file is of, and not that the rest of it is
/// whole.
#[test]
fn a_file_damaged_in_any_part_is_written_anew_and_kept_aside() {
    let (desk, session) = Desk::with(UnlockMode::Keychain, &["a"]);
    let whole = desk.file();
    let ends = [MAGIC.len() + 8, whole.len() - 1];
    for (round, at) in ends.into_iter().enumerate() {
        let mut damaged = desk.file();
        damaged[at] ^= 1;
        desk.put(&damaged);
        let kept = desk.vault.keep(&session).unwrap();
        assert_eq!(held(&desk.by_keychain().unwrap()), held(&kept));
        assert_eq!(desk.folders().len(), round + 1);
        desk.put(&whole);
    }
}

#[test]
fn a_seed_is_taken_in_each_of_its_forms_and_only_once() {
    let (desk, session) = Desk::with(UnlockMode::Keychain, &["mine"]);
    let seed = [0x42; SEED_LEN];
    let forms = [
        cardanowall::hex::encode(&seed),
        cardanowall::seed_encoding::encode_identity_seed(&seed).unwrap(),
    ];
    let import = |session: &UnlockedSession, text: &str| {
        desk.vault
            .import_identity(session, "imported".to_string(), &secret(text))
    };
    for form in &forms {
        let (with, added) = import(&session, form).unwrap();
        assert_eq!(with.identity_count(), 2);
        let id: Uuid = added.identity_id.parse().unwrap();
        assert_eq!(with.with_seed(id, |seed| *seed.expose()).unwrap(), seed);

        // The one that is here stays, with its id and label, and nothing is written.
        let archived = desk.vault.archive_identity(&with, id, true).unwrap().0;
        let whole = desk.file();
        let (same, known) = import(&archived, form).unwrap();
        assert_eq!(known.identity_id, added.identity_id);
        assert_eq!(held(&same), held(&archived));
        assert_eq!(desk.file(), whole);

        desk.put(&whole);
        std::fs::remove_file(desk.path()).unwrap();
    }
    for text in ["", "not a seed", &forms[0][1..]] {
        assert_eq!(failure(import(&session, text)), VaultError::SeedParse);
    }
}

#[test]
fn renaming_and_putting_away_change_only_that() {
    let (desk, session) = Desk::with(UnlockMode::Keychain, &["a", "b"]);
    let id = session.identities()[0].public().id;
    let mut expected = held(&session);

    let (renamed, projection) = desk
        .vault
        .rename_identity(&session, id, "Büro".to_string())
        .unwrap();
    expected[0].2 = "Büro".to_string();
    assert_eq!(held(&renamed), expected);
    assert_eq!(projection, session.projection(id).unwrap());

    for archived in [true, false] {
        let (session, projection) = desk.vault.archive_identity(&renamed, id, archived).unwrap();
        expected[0].4 = archived;
        assert_eq!(projection.archived, archived);
        assert_eq!(held(&desk.by_keychain().unwrap()), expected);
        // Each starts from the same session.
        assert_eq!(held(&session), expected);
        std::fs::remove_file(desk.path()).unwrap();
    }
}

#[test]
fn what_a_vault_does_not_take_is_refused_before_it_is_written() {
    let (desk, session) = Desk::with(UnlockMode::Keychain, &["a"]);
    let whole = desk.file();
    let id = session.identities()[0].public().id;
    let long = "x".repeat(MAX_LABEL_BYTES + 1);
    let unknown = Uuid::new_v4();
    let vault = &desk.vault;
    let refused = [
        vault.rename_identity(&session, id, long.clone()),
        vault.generate_identity(&session, long),
        vault.rename_identity(&session, unknown, "b".to_string()),
        vault.archive_identity(&session, unknown, true),
    ];
    let errors = refused.map(failure);
    assert_eq!(errors[..2], [VaultError::LabelTooLong; 2]);
    assert_eq!(errors[2..], [VaultError::UnknownIdentity; 2]);
    assert_eq!(desk.file(), whole);

    let fits = "x".repeat(MAX_LABEL_BYTES);
    let session = vault.rename_identity(&session, id, fits).unwrap().0;
    assert_eq!(held(&desk.by_keychain().unwrap()), held(&session));
    const { assert!(MAX_IDENTITIES >= 256) };
}

#[test]
fn a_locked_vault_says_what_opens_it_and_who_is_in_it() {
    let desk = Desk::new();
    assert_eq!(desk.vault.look(), Err(VaultError::NoVault));
    for mode in MODES {
        let (desk, session) = Desk::with(mode, &["a", "b"]);
        let looked = desk.vault.look().unwrap();
        assert_eq!(looked.mode, mode);
        let projections: Result<Vec<_>, _> = looked
            .identities
            .iter()
            .map(PublicIdentity::projection)
            .collect();
        assert_eq!(projections, session.projections());
    }
}

#[test]
fn a_vault_set_aside_is_kept_and_makes_room() {
    let (desk, session) = Desk::with(UnlockMode::Keychain, &["a"]);
    let mut kept = Vec::new();
    for _ in 0..2 {
        kept.push(desk.file());
        desk.vault.set_aside().unwrap();
        assert_eq!(failure(desk.vault.set_aside()), VaultError::NoVault);
        desk.vault.create(UnlockMode::Keychain, None).unwrap();
    }
    let aside = |folder: &Path| std::fs::read(folder.join(VAULT_FILE)).unwrap();
    let mut found: Vec<_> = desk.folders().iter().map(|folder| aside(folder)).collect();
    found.sort();
    kept.sort();
    assert_eq!(found, kept);

    // Put back, it opens as before.
    let first = desk.folders().into_iter().find_map(|folder| {
        desk.put(&aside(&folder));
        let opened = desk.by_keychain().unwrap();
        (opened.identity_count() == 1).then(|| held(&opened))
    });
    assert_eq!(first, Some(held(&session)));
}

#[test]
fn a_vault_written_by_the_first_version_opens() {
    let desk = Desk::new();
    desk.put(include_bytes!("testdata/first.vault"));
    let session = desk.by_passphrase(PASSPHRASE).unwrap();
    assert_eq!(session.mode(), UnlockMode::Both);
    let held = held(&session);
    let of = |label: &str| held.iter().find(|entry| entry.2 == label).unwrap();
    assert_eq!((of("Work").1, of("Work").4), ([0x11; 32], false));
    assert_eq!((of("Дом").1, of("Дом").4), ([0x22; 32], true));
}

/// Writes the file that the test above reads. Only for a new version of the format,
/// which gets a file of its own beside the ones of the earlier versions.
#[test]
#[ignore = "writes into the source tree"]
fn write_a_vault_to_keep() {
    let (desk, session) = Desk::with(UnlockMode::Both, &[]);
    let add = |session: &UnlockedSession, seed, label: &str| {
        let added = desk
            .vault
            .add_identity(session, &[seed; 32], label.to_string());
        added.unwrap()
    };
    let (session, _) = add(&session, 0x11, "Work");
    let (session, home) = add(&session, 0x22, "Дом");
    let id = home.identity_id.parse().unwrap();
    desk.vault.archive_identity(&session, id, true).unwrap();
    let to = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/vault/testdata");
    std::fs::create_dir_all(&to).unwrap();
    std::fs::write(to.join("first.vault"), desk.file()).unwrap();
}

#[test]
fn a_time_is_written_as_a_date() {
    assert_eq!(format_iso8601(0), "1970-01-01T00:00:00Z");
    assert_eq!(format_iso8601(951_782_400), "2000-02-29T00:00:00Z");
    assert_eq!(format_iso8601(1_700_000_000), "2023-11-14T22:13:20Z");
}
