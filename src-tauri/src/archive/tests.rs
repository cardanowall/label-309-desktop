//! An archive as a file: what opens it, and what does not.

use std::io::{Seek, Write as _};
use std::path::PathBuf;

use tempfile::TempDir;
use uuid::Uuid;
use zeroize::Zeroizing;

use super::*;
use crate::db::models::Contact;
use crate::db::{contacts, providers};
use crate::fixtures;
use crate::provider::account_with;
use crate::secret::SecretSeed;
use crate::vault::bundle::IdentityEntry;

const PASSPHRASE: &str = "correct horse battery staple";

fn passphrase() -> SecretInput {
    SecretInput::new(PASSPHRASE.to_string())
}

fn identity(seed: u8) -> IdentityEntry {
    IdentityEntry {
        id: Uuid::from_bytes([seed; 16]),
        seed: SecretSeed::new([seed; 32]),
        label: Zeroizing::new("Ann at work".to_string()),
        created_at: "2026-06-13T00:00:00Z".to_string(),
        archived: false,
    }
}

/// The user's data: a gateway and the contacts with these names.
fn data(names: &[&str]) -> ArchivedData {
    let (_dir, db) = fixtures::database();
    let conn = db.get().unwrap();
    let mut gateway = fixtures::provider("g", true);
    gateway.account = Some(account_with(&gateway.base_url, b"the key"));
    providers::insert(&conn, &gateway).unwrap();
    for (seed, name) in (1_u8..).zip(names) {
        // The addresses of the fixture are not real ones.
        let contact = Contact {
            x25519_recipient: None,
            xwing_recipient: None,
            ..fixtures::contact([seed; 32], name)
        };
        contacts::upsert(&conn, &contact).unwrap();
    }
    db.archive().unwrap()
}

fn contents(secrets: Secrets) -> Contents {
    Contents {
        created_at: 1_766_700_000,
        secrets,
        data: data(&["Ben"]),
    }
}

fn save_in(dir: &TempDir, contents: Contents) -> (PathBuf, Result<(), ArchiveError>) {
    let path = dir.path().join("mine.cwbackup");
    let saves = Saves::new(dir.path()).unwrap();
    let saved = save(
        &saves,
        &Destination::chosen(path.clone()),
        &|| true,
        contents,
        &passphrase(),
    );
    (path, saved)
}

/// The bytes of an archive with these contents.
fn written(contents: Contents) -> Vec<u8> {
    let dir = TempDir::new().unwrap();
    let (path, saved) = save_in(&dir, contents);
    saved.unwrap();
    std::fs::read(path).unwrap()
}

fn read(bytes: &[u8], passphrase: &SecretInput) -> Result<Contents, ArchiveError> {
    let mut file = tempfile::tempfile().unwrap();
    file.write_all(bytes).unwrap();
    Seek::rewind(&mut file).unwrap();
    open(&mut file, passphrase)
}

#[test]
fn an_archive_gives_back_what_was_put_into_it() {
    let secrets = Secrets {
        identities: Some(vec![identity(7)]),
        keys: Some(vec![GatewayKey {
            gateway: "g".to_string(),
            key: Zeroizing::new("the key".to_string()),
        }]),
    };
    let bytes = written(contents(secrets));
    let read = read(&bytes, &passphrase()).unwrap();
    assert_eq!(read.created_at, 1_766_700_000);
    let identities = read.secrets.identities.unwrap();
    assert_eq!(identities.len(), 1);
    assert_eq!(identities[0].id, identity(7).id);
    assert_eq!(identities[0].seed.expose(), &[7; 32]);
    assert_eq!(*identities[0].label, "Ann at work");
    let keys = read.secrets.keys.unwrap();
    assert_eq!((&*keys[0].gateway, &**keys[0].key), ("g", "the key"));
    let people = contacts::list(read.data.conn()).unwrap();
    assert_eq!(people[0].label, "Ben");
    // Neither what is secret nor what is not can be read without the passphrase.
    for hidden in ["Ann at work", "the key", "Ben", "SQLite format"] {
        let hidden = hidden.as_bytes();
        assert!(!bytes.windows(hidden.len()).any(|part| part == hidden));
    }
}

#[test]
fn what_the_user_did_not_want_in_it_is_not_there() {
    let read = read(&written(contents(Secrets::default())), &passphrase()).unwrap();
    assert!(read.secrets.identities.is_none() && read.secrets.keys.is_none());
}

#[test]
fn another_passphrase_is_told_from_a_damaged_file() {
    let bytes = written(contents(Secrets::default()));
    for other in [
        "correct horse battery stable",
        "",
        "not a \u{ffff} character",
    ] {
        let opened = read(&bytes, &SecretInput::new(other.to_string()));
        assert!(matches!(opened, Err(ArchiveError::WrongPassphrase)));
    }
    let weak = contents(Secrets::default());
    let dir = TempDir::new().unwrap();
    let saves = Saves::new(dir.path()).unwrap();
    let path = dir.path().join("weak");
    let saved = save(
        &saves,
        &Destination::chosen(path.clone()),
        &|| true,
        weak,
        &SecretInput::new("seven77".to_string()),
    );
    assert!(matches!(saved, Err(ArchiveError::PassphraseUnusable)));
    assert!(!path.exists());
}

#[test]
fn a_file_that_is_not_as_it_was_written_is_refused() {
    type Change<'a> = &'a dyn Fn(&mut Vec<u8>);
    let whole = written(contents(Secrets::default()));
    let changed = |change: Change<'_>| {
        let mut bytes = whole.clone();
        change(&mut bytes);
        read(&bytes, &passphrase())
    };
    let len = whole.len();
    let damaged: [(&str, Change<'_>); 9] = [
        ("empty", &|bytes| bytes.clear()),
        ("no archive", &|bytes| bytes[0] ^= 1),
        ("version 0", &|bytes| bytes[9] = 0),
        ("only a header", &|bytes| bytes.truncate(70)),
        ("cut", &|bytes| bytes.truncate(len - 1)),
        ("cut between two chunks", &|bytes| {
            bytes.truncate(70 + 65_552)
        }),
        ("grown", &|bytes| bytes.push(0)),
        ("changed at the beginning", &|bytes| bytes[80] ^= 1),
        ("changed at the end", &|bytes| bytes[len - 1] ^= 1),
    ];
    for (what, change) in damaged {
        let opened = changed(change);
        assert!(matches!(opened, Err(ArchiveError::Damaged)), "{what}");
    }
    let newer = changed(&|bytes| bytes[9] = 2);
    assert!(matches!(newer, Err(ArchiveError::Newer)));
    // More memory than any passphrase takes is not asked for.
    let dear = changed(&|bytes| bytes[26] = 0xff);
    assert!(matches!(dear, Err(ArchiveError::Damaged)));
}

#[test]
fn what_the_app_would_not_have_written_is_refused() {
    let dir = TempDir::new().unwrap();
    let with = |sql: &str| {
        let data = data(&["Ben"]);
        data.conn().execute_batch(sql).unwrap();
        let contents = Contents {
            data,
            ..contents(Secrets::default())
        };
        save_in(&dir, contents)
    };
    assert!(with("").1.is_ok());
    for sql in [
        "UPDATE provider SET base_url = 'file:///etc'",
        "UPDATE provider SET base_url = base_url || '/'",
        "UPDATE contact SET fingerprint = 'another'",
        "UPDATE contact SET x25519_recipient = 'no address'",
        "INSERT INTO draft VALUES ('d', 'public', '{}', '', 0, 1)",
        "INSERT INTO sent (poe_id, network, status, created_at, item_count, record_sha256) \
         VALUES ('p', 'no network', 'queued', 1, 1, 'aa')",
        "INSERT INTO sent (poe_id, network, status, created_at, item_count, record_sha256, \
         recipients_json) VALUES ('p', 'mainnet', 'queued', 1, 1, 'aa', '{}')",
        "INSERT INTO publication (id, author, provider_id, provider_fingerprint, network, \
           budget_usd_micros, wish, created_at) \
         VALUES ('../p', 'i', 'g', 'f', 'mainnet', 1, 'publish', 1)",
        "INSERT INTO publication (id, author, provider_id, provider_fingerprint, network, \
           budget_usd_micros, wish, created_at) \
         VALUES ('../p', 'i', 'g', 'f', 'mainnet', 1, 'give-up', 1); \
         INSERT INTO publish_part (publication_id, position, plan_json, price_json, what, \
           may_be_published) \
         VALUES ('../p', 0, '{}', '{}', 'w', 1)",
    ] {
        let (_, saved) = with(sql);
        assert!(matches!(saved, Err(ArchiveError::NotSaved(_))), "{sql}");
    }
    // A key goes to the address that it was used for, and to no other.
    for (gateway, key) in [("another", "the key"), ("g", "another key")] {
        let secrets = Secrets {
            identities: None,
            keys: Some(vec![GatewayKey {
                gateway: gateway.to_string(),
                key: Zeroizing::new(key.to_string()),
            }]),
        };
        assert!(save_in(&dir, contents(secrets)).1.is_err(), "{gateway}");
    }
}

#[test]
fn an_archive_that_is_not_finished_leaves_the_one_that_was_there() {
    let dir = TempDir::new().unwrap();
    let (path, saved) = save_in(&dir, contents(Secrets::default()));
    saved.unwrap();
    let before = std::fs::read(&path).unwrap();
    let saves = Saves::new(dir.path()).unwrap();
    let asked = std::cell::Cell::new(0);
    let allowed = || {
        asked.set(asked.get() + 1);
        asked.get() < 3
    };
    let again = contents(Secrets::default());
    let saved = save(
        &saves,
        &Destination::chosen(path.clone()),
        &allowed,
        again,
        &passphrase(),
    );
    let is_revoked = matches!(saved, Err(ArchiveError::NotSaved(SaveError::Revoked)));
    assert!(is_revoked);
    assert_eq!(std::fs::read(&path).unwrap(), before);
}
