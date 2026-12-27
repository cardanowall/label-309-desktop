//! Opening the databases, what they hold back from a bad write, and the user's own
//! tables. What comes from a gateway is tested beside its code.

use rusqlite::Connection;
use tempfile::TempDir;

use super::*;
use crate::db::models::{Contact, InboxMatch};
use crate::fixtures::{
    self, database, identity, key_of, provider, shown, shown_from, signer, take, take_from, tx,
    Fixture,
};
use crate::network::DeploymentNetwork;

/// Whether SQLite finds the whole database sound, indexes included.
fn integrity_check(conn: &Connection) -> rusqlite::Result<bool> {
    let result: String = conn.pragma_query_value(None, "integrity_check", |row| row.get(0))?;
    Ok(result == "ok")
}

// --- opening ---------------------------------------------------------------

#[test]
fn a_new_folder_gets_both_databases_and_opens_again() {
    let (dir, db) = database();
    {
        let conn = db.get().unwrap();
        assert!(integrity_check(&conn).unwrap());
        for name in ["main", "records"] {
            let mode: String = conn
                .pragma_query_value(Some(name), "journal_mode", |row| row.get(0))
                .unwrap();
            assert_eq!(mode, "wal", "{name}");
        }
        providers::insert(&conn, &provider("p", true)).unwrap();
    }
    take(&db, &[Fixture::open(b"a").row(&tx(1), 1)]);
    drop(db);

    let db = Database::open(dir.path()).unwrap();
    let conn = db.get().unwrap();
    assert!(providers::get(&conn, "p").unwrap().is_some());
    assert!(records::get(&conn, shown(&conn), &tx(1)).unwrap().is_some());
}

#[test]
fn a_write_of_the_users_data_waits_for_the_disk() {
    const NORMAL: i64 = 1;
    const FULL: i64 = 2;
    let (_dir, db) = database();
    let conn = db.get().unwrap();
    let level = |name| -> i64 {
        conn.pragma_query_value(Some(name), "synchronous", |row| row.get(0))
            .unwrap()
    };
    assert_eq!((level("main"), level("records")), (FULL, NORMAL));
    let flushes: bool = conn
        .pragma_query_value(None, "fullfsync", |row| row.get(0))
        .unwrap();
    assert!(flushes);
}

#[test]
fn nobody_else_can_write_once_a_transaction_has_begun() {
    // Otherwise one that reads first and writes then would be refused, however long it
    // waited, when another has written in between.
    let (_dir, db) = database();
    let other = db.get().unwrap();
    other.busy_timeout(std::time::Duration::ZERO).unwrap();
    db.with_tx(|tx| {
        assert!(providers::list(tx)?.is_empty());
        assert!(providers::insert(&other, &provider("other", false)).is_err());
        providers::insert(tx, &provider("first", false))
    })
    .unwrap();
    providers::insert(&other, &provider("other", false)).unwrap();
    assert_eq!(providers::list(&other).unwrap().len(), 2);
}

#[test]
fn reads_of_one_snapshot_do_not_see_a_write_between_them() {
    let (_dir, db) = database();
    let counts = db
        .with_snapshot(|conn| {
            let before = providers::list(conn)?.len();
            providers::insert(&db.get().unwrap(), &provider("p", true))?;
            Ok((before, providers::list(conn)?.len()))
        })
        .unwrap();
    assert_eq!(counts, (0, 0));
    assert_eq!(providers::list(&db.get().unwrap()).unwrap().len(), 1);
}

#[test]
fn migration_runner_refuses_a_future_schema_version() {
    let dir = TempDir::new().expect("temp dir");
    // A fresh, fully migrated DB…
    {
        let _db = Database::open(dir.path()).unwrap();
    }
    // …whose user_version is then forced PAST what this binary knows.
    let path = dir.path().join(USER_FILE);
    {
        let conn = Connection::open(&path).unwrap();
        let future = migrations::target_version() + 5;
        conn.pragma_update(None, "user_version", future).unwrap();
    }
    // Re-opening with the older binary must fail closed, not silently proceed, and
    // must say that the file is newer rather than broken.
    let err = Database::open(dir.path()).err().expect("must fail closed");
    assert!(
        matches!(err, OpenError::Newer { found, supported } if found == supported + 5),
        "{err:?}"
    );
}

#[test]
fn a_newer_schema_that_cannot_be_parsed_is_newer_and_not_damaged() {
    let dir = TempDir::new().unwrap();
    drop(Database::open(dir.path()).unwrap());
    {
        let conn = Connection::open(dir.path().join(USER_FILE)).unwrap();
        conn.execute_batch(
            "PRAGMA writable_schema = ON;
             UPDATE sqlite_schema SET sql = 'CREATE TABLE t (a) WITH FEATURE'
             WHERE type = 'table' AND name = 'provider';",
        )
        .unwrap();
        let future = migrations::target_version() + 1;
        conn.pragma_update(None, "user_version", future).unwrap();
    }
    let err = Database::open(dir.path()).err().expect("must not open");
    assert!(matches!(err, OpenError::Newer { .. }), "{err:?}");
}

#[test]
fn a_page_that_could_not_be_read_is_not_a_damaged_one() {
    let page = |code: i32| {
        format!(
            "*** in database main ***\nTree 5 page 9: unable to get the page. error code={code}"
        )
    };
    let io_error = rusqlite::ffi::SQLITE_IOERR;
    let io_error_read = rusqlite::ffi::SQLITE_IOERR_READ;
    for code in [io_error, io_error_read] {
        let err = judge(page(code)).unwrap_err();
        assert!(matches!(err, OpenError::Unavailable(_)), "{code}: {err:?}");
    }
    let err = judge("Freelist: failed to get page 7".to_string()).unwrap_err();
    assert!(matches!(err, OpenError::Unavailable(_)), "{err:?}");
    for damage in [
        page(rusqlite::ffi::SQLITE_CORRUPT),
        "row 3 missing from index i".to_string(),
    ] {
        let err = judge(damage).unwrap_err();
        assert!(matches!(err, OpenError::Damaged(_)), "{err:?}");
    }
    assert!(judge("ok".to_string()).is_ok());
}

#[cfg(unix)]
#[test]
fn a_database_that_may_only_be_read_is_not_opened() {
    use std::os::unix::fs::PermissionsExt;
    let dir = TempDir::new().unwrap();
    let file = dir.path().join(USER_FILE);
    // Not made by `Database`, whose pool may close a connection a moment later in a thread
    // of its own. While one is open, SQLite does not open the file again but goes on with
    // what it has, and that may be written to.
    let mut conn = Connection::open(&file).unwrap();
    conn.pragma_update(None, "journal_mode", "WAL").unwrap();
    migrations::run(&mut conn).unwrap();
    conn.close().unwrap();
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o444)).unwrap();
    let err = Database::open(dir.path()).err().expect("must not open");
    assert!(matches!(err, OpenError::Unavailable(_)), "{err:?}");
}

/// Overwrite `len` bytes of the database file at `offset` with garbage.
fn damage(dir: &TempDir, offset: u64, len: usize) {
    use std::io::{Seek, SeekFrom, Write};
    let file = dir.path().join(USER_FILE);
    fixtures::wait_until_closed(&file);
    let mut file = std::fs::File::options().write(true).open(file).unwrap();
    file.seek(SeekFrom::Start(offset)).unwrap();
    file.write_all(&vec![0xA5; len]).unwrap();
}

#[test]
fn a_file_that_is_not_a_database_is_reported_as_damaged() {
    let dir = TempDir::new().unwrap();
    drop(Database::open(dir.path()).unwrap());
    damage(&dir, 0, 4096);
    let err = Database::open(dir.path()).err().expect("must not open");
    assert!(matches!(err, OpenError::Damaged(_)), "{err:?}");
    assert!(err.is_about_the_file());
}

#[test]
fn a_damaged_page_is_found_when_the_database_opens() {
    // The header is intact and the schema reads, so without looking for it the
    // damage would surface later, in whatever query first touches the page.
    let dir = TempDir::new().unwrap();
    {
        let db = Database::open(dir.path()).unwrap();
        let conn = db.get().unwrap();
        for i in 0..400 {
            providers::insert(&conn, &provider(&format!("p{i}"), false)).unwrap();
        }
    }
    let size = std::fs::metadata(dir.path().join(USER_FILE)).unwrap().len();
    damage(&dir, size - 8192, 4096);
    let err = Database::open(dir.path()).err().expect("must not open");
    assert!(matches!(err, OpenError::Damaged(_)), "{err:?}");
}

#[test]
fn a_folder_that_cannot_hold_the_database_is_not_the_fault_of_the_file() {
    let dir = TempDir::new().unwrap();
    // A folder where the file should be.
    std::fs::create_dir(dir.path().join(USER_FILE)).unwrap();
    let err = Database::open(dir.path()).err().expect("must not open");
    assert!(matches!(err, OpenError::Unavailable(_)), "{err:?}");
    assert!(!err.is_about_the_file());
    // The error goes to the log, and the path names the user.
    let folder = dir.path().to_string_lossy().into_owned();
    assert!(!err.to_string().contains(&folder), "{err}");
}

#[test]
fn the_records_are_started_anew_whatever_is_wrong_with_them() {
    let spoil: [fn(&std::path::Path); 3] = [
        |file| std::fs::write(file, b"not a database").unwrap(),
        |file| {
            let conn = Connection::open(file).unwrap();
            conn.pragma_update(None, "user_version", 99).unwrap();
        },
        |file| std::fs::remove_file(file).unwrap(),
    ];
    for spoil in spoil {
        let (dir, db) = database();
        providers::insert(&db.get().unwrap(), &provider("p", true)).unwrap();
        take(&db, &[Fixture::open(b"a").row(&tx(1), 1)]);
        drop(db);
        let file = dir.path().join("records.db");
        fixtures::wait_until_closed(&file);
        spoil(&file);

        let db = Database::open(dir.path()).expect("opens without the records");
        let conn = db.get().unwrap();
        assert!(records::get(&conn, shown(&conn), &tx(1)).unwrap().is_none());
        assert!(providers::get(&conn, "p").unwrap().is_some());
        drop(conn);
        // And they can be read again.
        assert_eq!(take(&db, &[Fixture::open(b"a").row(&tx(1), 1)]).inserted, 1);
    }
}

// --- the copy --------------------------------------------------------------

#[test]
fn the_copy_is_made_again_only_after_a_change() {
    let (dir, db) = database();
    assert_eq!(spare::usable(dir.path()), None);
    assert!(db.copy_if_changed().unwrap());
    assert!(!db.copy_if_changed().unwrap());
    // What can be read again does not make a new copy.
    take(&db, &[Fixture::open(b"a").row(&tx(1), 1)]);
    assert!(!db.copy_if_changed().unwrap());

    providers::insert(&db.get().unwrap(), &provider("p", true)).unwrap();
    assert!(db.copy_if_changed().unwrap());
    assert!(!db.copy_if_changed().unwrap());
    assert!(spare::usable(dir.path()).is_some());
}

#[test]
fn a_change_is_copied_whatever_the_clock_says() {
    let (dir, db) = database();
    assert!(db.copy_if_changed().unwrap());
    let copy = dir.path().join(spare::FILE);
    let in_the_future = std::time::SystemTime::now() + std::time::Duration::from_secs(900_000);
    let set_time = |path: &std::path::Path| {
        let file = std::fs::File::options().write(true).open(path).unwrap();
        file.set_modified(in_the_future).unwrap();
    };
    set_time(&copy);
    providers::insert(&db.get().unwrap(), &provider("p", true)).unwrap();
    assert!(db.copy_if_changed().unwrap());
    let copied = Connection::open(&copy).unwrap();
    assert!(providers::get(&copied, "p").unwrap().is_some());

    // The copy is as good as it was at the last look, not as when it was made.
    let looked_at = spare::usable(dir.path()).unwrap();
    set_time(&copy);
    assert!(!db.copy_if_changed().unwrap());
    assert!((spare::usable(dir.path()).unwrap() - looked_at).abs() < 60);
}

#[test]
fn a_copy_of_damaged_data_does_not_replace_a_good_one() {
    let (dir, db) = database();
    let conn = db.get().unwrap();
    db.copy_if_changed().unwrap();
    let copy = dir.path().join(spare::FILE);
    let good = std::fs::read(&copy).unwrap();
    // Making a copy does not look at what a row refers to.
    conn.pragma_update(None, "foreign_keys", "OFF").unwrap();
    crate::db::sent::insert(&conn, &fixtures::sent("poe", "submitted")).unwrap();
    conn.execute("UPDATE sent SET provider_id = 'nobody'", [])
        .unwrap();
    assert!(db.copy_if_changed().is_err());
    assert_eq!(std::fs::read(&copy).unwrap(), good);
    // It is tried again, and made once the data is whole.
    conn.execute("UPDATE sent SET provider_id = NULL", [])
        .unwrap();
    assert!(db.copy_if_changed().unwrap());
}

#[test]
fn a_log_without_its_database_is_not_thrown_away() {
    for spoil in [
        (|file| std::fs::remove_file(file).unwrap()) as fn(&std::path::Path),
        |file| std::fs::write(file, b"").unwrap(),
    ] {
        let dir = TempDir::new().unwrap();
        let log = dir.path().join(format!("{USER_FILE}-wal"));
        drop(Database::open(dir.path()).unwrap());
        let file = dir.path().join(USER_FILE);
        fixtures::wait_until_closed(&file);
        std::fs::write(&log, b"the last changes").unwrap();
        spoil(&file);
        let err = Database::open(dir.path()).err().expect("must not open");
        assert!(matches!(err, OpenError::Damaged(_)), "{err:?}");
        assert_eq!(std::fs::read(&log).unwrap(), b"the last changes");
    }
}

#[cfg(unix)]
#[test]
fn a_file_that_cannot_be_looked_at_is_not_taken_for_one_that_is_not_there() {
    let names = [format!("{USER_FILE}-wal"), spare::FILE.to_string()];
    for name in names {
        let dir = TempDir::new().unwrap();
        // A link to itself: there is something, and nobody can say what.
        std::os::unix::fs::symlink(&name, dir.path().join(&name)).unwrap();
        let err = Database::open(dir.path()).err().expect("must not open");
        assert!(matches!(err, OpenError::Unavailable(_)), "{name}: {err:?}");
        assert!(!dir.path().join(USER_FILE).exists());
    }
}

#[test]
fn a_copy_without_its_original_is_not_covered_by_an_empty_database() {
    let (dir, db) = database();
    providers::insert(&db.get().unwrap(), &provider("p", true)).unwrap();
    db.copy_if_changed().unwrap();
    drop(db);
    fixtures::wait_until_closed(&dir.path().join(USER_FILE));
    for suffix in FILE_SUFFIXES {
        let _ = std::fs::remove_file(dir.path().join(format!("{USER_FILE}{suffix}")));
    }
    let err = Database::open(dir.path()).err().expect("must not open");
    assert!(err.is_about_the_file());
    assert!(!dir.path().join(USER_FILE).exists());
    assert!(spare::usable(dir.path()).is_some());
}

#[test]
fn a_damaged_or_newer_copy_is_not_offered() {
    let (dir, db) = database();
    db.copy_if_changed().unwrap();
    let copy = dir.path().join(spare::FILE);
    Connection::open(&copy)
        .unwrap()
        .pragma_update(None, "user_version", migrations::target_version() + 1)
        .unwrap();
    assert_eq!(spare::usable(dir.path()), None);
    std::fs::write(&copy, b"not a database").unwrap();
    assert_eq!(spare::usable(dir.path()), None);
}

#[test]
fn a_file_without_a_table_is_not_taken_for_whole() {
    let (dir, db) = database();
    db.copy_if_changed().unwrap();
    drop(db);
    let drop_table = |file: &str, table: &str| {
        let conn = Connection::open(dir.path().join(file)).unwrap();
        conn.pragma_update(None, "foreign_keys", "OFF").unwrap();
        conn.execute(&format!("DROP TABLE {table}"), []).unwrap();
    };
    drop_table("records.db", "record_body");
    fixtures::wait_until_closed(&dir.path().join("records.db"));
    let db = Database::open(dir.path()).unwrap();
    assert_eq!(take(&db, &[Fixture::open(b"a").row(&tx(1), 1)]).inserted, 1);
    drop(db);

    drop_table(USER_FILE, "contact");
    let err = Database::open(dir.path()).err().expect("must not open");
    assert!(matches!(err, OpenError::Damaged(_)), "{err:?}");
    assert!(spare::usable(dir.path()).is_some());
    drop_table(spare::FILE, "contact");
    assert_eq!(spare::usable(dir.path()), None);
}

#[test]
fn records_found_damaged_while_in_use_are_read_anew_after_the_next_start() {
    let (dir, db) = database();
    take(&db, &[Fixture::open(b"a").row(&tx(1), 1)]);
    db.renew_records_at_next_start();
    drop(db);
    // The app that starts next is another process, and the one before it has ended.
    fixtures::wait_until_closed(&dir.path().join("records.db"));
    for inserted in [1, 0] {
        let db = Database::open(dir.path()).unwrap();
        let taken = take(&db, &[Fixture::open(b"a").row(&tx(1), 1)]);
        assert_eq!(taken.inserted, inserted, "once is enough");
    }
}

// --- the user's tables -----------------------------------------------------

#[test]
fn one_gateway_is_active() {
    let (_dir, db) = database();
    let conn = db.get().unwrap();
    providers::insert(&conn, &provider("p1", true)).unwrap();
    providers::insert(&conn, &provider("p2", false)).unwrap();
    providers::set_active(&conn, "p2").unwrap();
    assert_eq!(providers::active(&conn).unwrap().unwrap().id, "p2");
    assert!(!providers::get(&conn, "p1").unwrap().unwrap().is_active);
}

#[test]
fn a_gateway_without_a_connection_is_forgotten_with_its_records() {
    let (_dir, db) = database();
    let conn = db.get().unwrap();
    let gateway = |id: &str, base_url: &str| crate::db::models::Provider {
        base_url: base_url.to_string(),
        ..provider(id, false)
    };
    let (one, two) = ("https://one.example", "https://two.example");
    providers::insert(&conn, &gateway("p1", one)).unwrap();
    providers::insert(&conn, &gateway("p2", two)).unwrap();
    let page = [
        Fixture::sealed(b"a", &[[1; 32]])
            .signed_by([7; 32])
            .row(&tx(1), 1),
        crate::fixtures::row_of(b"\xff", &tx(2), 2),
    ];
    let of = |base_url: &str| {
        let shown = shown_from(&conn, base_url, DeploymentNetwork::Mainnet);
        records::get(&conn, shown, &tx(1)).unwrap()
    };
    for base_url in [one, two] {
        take_from(&db, base_url, DeploymentNetwork::Mainnet, &page);
        let found = InboxMatch {
            mirror_seq: of(base_url).unwrap().mirror_seq,
            item_idx: 0,
            slot_idx: 0,
            identity_id: "me".into(),
        };
        inbox::insert_match(&conn, &found).unwrap();
    }
    let there = shown_from(&conn, two, DeploymentNetwork::Mainnet);
    inbox::mark_read(&conn, there, &key_of(&conn, there, &tx(1)), true).unwrap();

    feeds::forget_unused(&db).unwrap();
    assert!(of(one).is_some() && of(two).is_some());
    // Another address is another gateway.
    providers::set_address(&conn, &gateway("p1", one), "p1", "https://new.example").unwrap();
    feeds::forget_unused(&db).unwrap();
    assert!(of(one).is_none() && of(two).is_some());
    let shown = shown_from(&conn, two, DeploymentNetwork::Mainnet);
    let messages = inbox::page(&conn, shown, Default::default(), None, 10).unwrap();
    assert_eq!(messages.len(), 1);
    assert!(messages[0].read);

    // It is read from the top if the user connects to it again.
    assert_eq!(
        take_from(&db, one, DeploymentNetwork::Mainnet, &page).inserted,
        1
    );
}

#[test]
fn a_gateway_that_is_connected_again_while_it_is_forgotten_is_read_from_its_top() {
    let (_dir, db) = database();
    let conn = db.get().unwrap();
    let base_url = "https://one.example";
    let there = || feeds::get(&conn, base_url, DeploymentNetwork::Mainnet).unwrap();
    let mut rows: Vec<_> = (0..5)
        .map(|n| Fixture::open(&[n]).row(&tx(n.into()), n.into()))
        .collect();
    rows.push(crate::fixtures::row_of(b"\xff", &tx(9), 9));
    take_from(&db, base_url, DeploymentNetwork::Mainnet, &rows);
    conn.execute(
        "UPDATE feed SET read_to_height = 4, tip_height = 20, top_read_at = 1",
        [],
    )
    .unwrap();

    assert!(feeds::forget_some(&db, 2).unwrap());
    let feed = there().expect("it still has records");
    assert_eq!(records::count(&conn, feed.shown()).unwrap(), 3);
    assert_eq!((feed.read_to_height, feed.top_read_at), (None, None));
    // The user connects to it again.
    providers::insert(
        &conn,
        &crate::db::models::Provider {
            base_url: base_url.to_string(),
            ..provider("p1", false)
        },
    )
    .unwrap();
    assert!(!feeds::forget_some(&db, 2).unwrap());
    assert_eq!(records::count(&conn, feed.shown()).unwrap(), 3);

    providers::delete(&conn, "p1").unwrap();
    feeds::forget_unused(&db).unwrap();
    assert_eq!(there(), None);
    for table in ["record", "record_body", "record_hash", "unreadable_record"] {
        let sql = format!("SELECT COUNT(*) FROM {table}");
        let left: i64 = conn.query_row(&sql, [], |row| row.get(0)).unwrap();
        assert_eq!(left, 0, "{table}");
    }
}

#[test]
fn an_identity_that_is_gone_takes_what_was_found_for_it() {
    let (_dir, db) = database();
    let conn = db.get().unwrap();
    let (mut kept, gone) = (identity([1; 32]), identity([2; 32]));
    identities::reconcile(&conn, &[kept.clone(), gone.clone()]).unwrap();
    take(&db, &[Fixture::open(b"a").row(&tx(1), 1)]);
    let mirror_seq = records::get(&conn, shown(&conn), &tx(1))
        .unwrap()
        .unwrap()
        .mirror_seq;
    let progress = scans::IdentityScan {
        watermark: mirror_seq,
        backfilled: true,
        crypto_profile: 1,
    };
    for id in [&kept.identity_id, &gone.identity_id] {
        inbox::insert_match(
            &conn,
            &InboxMatch {
                mirror_seq,
                item_idx: 0,
                slot_idx: 0,
                identity_id: id.clone(),
            },
        )
        .unwrap();
        let start = scans::IdentityScan::default();
        assert!(db
            .with_tx(|tx| scans::advance(tx, id, start, progress))
            .unwrap());
    }

    kept.archived = true;
    identities::reconcile(&conn, &[kept.clone()]).unwrap();
    let left = identities::list(&conn).unwrap();
    assert_eq!(left.len(), 1);
    assert!(left[0].archived);
    let messages = inbox::page(&conn, shown(&conn), Default::default(), None, 10).unwrap();
    assert_eq!(messages[0].recipients.len(), 1);
    assert_eq!(messages[0].recipients[0].identity_id, kept.identity_id);
    assert_eq!(scans::get(&conn, &kept.identity_id).unwrap(), progress);
    // If it comes back, it tries every record again: one who is still at work for it
    // does not say otherwise.
    let start = scans::IdentityScan::default();
    assert_eq!(scans::get(&conn, &gone.identity_id).unwrap(), start);
    assert!(!db
        .with_tx(|tx| scans::advance(tx, &gone.identity_id, start, progress))
        .unwrap());
}

#[test]
fn a_publication_outlives_its_gateway_and_its_identity() {
    let (_dir, db) = database();
    let conn = db.get().unwrap();
    let me = identity([1; 32]);
    providers::insert(&conn, &provider("p1", true)).unwrap();
    identities::reconcile(&conn, std::slice::from_ref(&me)).unwrap();
    let mut published = fixtures::sent("poe", "submitting");
    published.provider_id = Some("p1".to_string());
    published.identity_id = Some(me.identity_id);
    sent::insert(&conn, &published).unwrap();

    providers::delete(&conn, "p1").unwrap();
    identities::reconcile(&conn, &[]).unwrap();
    published.provider_id = None;
    published.identity_id = None;
    assert_eq!(sent::get(&conn, "poe").unwrap(), Some(published));
}

#[test]
fn sent_merkle_leaves_replace_validate_and_cascade() {
    let (_dir, db) = database();
    let conn = db.get().unwrap();
    sent::insert(&conn, &fixtures::sent("poe_leaves", "submitting")).unwrap();

    // Round trip in tree order.
    let first: Vec<String> = vec!["aa".repeat(32), "bb".repeat(32), "cc".repeat(32)];
    sent::set_merkle_leaves(&conn, "poe_leaves", &first).unwrap();
    assert_eq!(sent::merkle_leaves(&conn, "poe_leaves").unwrap(), first);

    // A re-write REPLACES the prior set (the idempotent-replay shape).
    let second: Vec<String> = vec!["dd".repeat(32), "ee".repeat(32)];
    sent::set_merkle_leaves(&conn, "poe_leaves", &second).unwrap();
    assert_eq!(sent::merkle_leaves(&conn, "poe_leaves").unwrap(), second);

    // The schema refuses a wrong-length leaf AND a 64-char value outside the
    // lowercase-hex class (uppercase included — the store is canonical).
    for bad in ["ab", &"zz".repeat(32), &"AB".repeat(32)] {
        assert!(
            conn.execute(
                "INSERT INTO sent_merkle_leaves (poe_id, leaf_index, leaf_hex) VALUES (?1, 99, ?2)",
                rusqlite::params!["poe_leaves", bad],
            )
            .is_err(),
            "a leaf that is not canonical 64-lowercase-hex must be refused by the schema: {bad}"
        );
    }

    // Deleting the Sent row cascades its leaves away.
    conn.execute("DELETE FROM sent WHERE poe_id = 'poe_leaves'", [])
        .unwrap();
    assert!(sent::merkle_leaves(&conn, "poe_leaves").unwrap().is_empty());
}

#[test]
fn contacts_are_kept_until_removed() {
    let (_dir, db) = database();
    let conn = db.get().unwrap();
    let key = signer([3; 32]);
    let contact = Contact {
        ed25519_pub: key.clone(),
        label: "Bob".to_string(),
        fingerprint: "f".to_string(),
        x25519_recipient: None,
        xwing_recipient: None,
        verified_via: Some("manual".to_string()),
        verified_at: Some(1_700),
        notes: None,
        added_at: 1_700,
    };
    contacts::upsert(&conn, &contact).unwrap();
    assert_eq!(contacts::by_fingerprint(&conn, "f").unwrap(), [contact]);
    contacts::delete(&conn, &key).unwrap();
    assert!(contacts::get(&conn, &key).unwrap().is_none());
}

#[test]
fn contact_keys_are_normalized_to_lowercase_at_the_dao_boundary() {
    // A contact is found by a record's signer, which is stored in lowercase. So a
    // key typed or pasted in any other case must become the same contact.
    let (_dir, db) = database();
    let conn = db.get().unwrap();

    let mixed_case = "ABCdef".repeat(10) + "ABCD"; // 64 mixed-case hex chars
    let expected = mixed_case.to_lowercase();
    contacts::upsert(
        &conn,
        &Contact {
            ed25519_pub: mixed_case.clone(),
            label: "Mixed".to_string(),
            fingerprint: "fp".to_string(),
            x25519_recipient: None,
            xwing_recipient: None,
            verified_via: None,
            verified_at: None,
            notes: None,
            added_at: 1,
        },
    )
    .unwrap();

    // The stored key is lowercase, so the badge join (against lowercase signers)
    // resolves.
    let stored = contacts::list(&conn).unwrap();
    assert_eq!(stored.len(), 1);
    assert_eq!(
        stored[0].ed25519_pub, expected,
        "the contact key is stored lowercase"
    );

    // A lookup or delete by the original mixed-case key still resolves the row.
    assert!(
        contacts::get(&conn, &mixed_case).unwrap().is_some(),
        "get by the mixed-case key resolves the normalized row"
    );
    contacts::delete(&conn, &mixed_case).unwrap();
    assert!(
        contacts::get(&conn, &expected).unwrap().is_none(),
        "delete by the mixed-case key removes the normalized row"
    );
}

#[test]
fn boolean_columns_reject_out_of_range_values() {
    let (_dir, db) = database();
    let conn = db.get().unwrap();
    providers::insert(&conn, &provider("p1", true)).unwrap();
    // A raw write of a non-boolean into a CHECK (col IN (0,1)) column is refused.
    let err = conn.execute("UPDATE provider SET is_active = 2 WHERE id = 'p1'", []);
    assert!(err.is_err(), "is_active CHECK must reject the value 2");
}

#[test]
fn strict_tables_reject_a_non_integer_in_an_integer_column() {
    let (_dir, db) = database();
    let conn = db.get().unwrap();
    providers::insert(&conn, &provider("p1", true)).unwrap();
    // STRICT refuses a text value bound into an INTEGER column.
    let err = conn.execute(
        "UPDATE provider SET created_at = 'not-an-int' WHERE id = 'p1'",
        [],
    );
    assert!(
        err.is_err(),
        "STRICT must reject a text value in an INTEGER column"
    );
}
