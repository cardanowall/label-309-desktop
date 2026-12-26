//! What becomes of the rows of a feed, and how the records are read back.

use super::*;
use crate::fixtures::{
    block_time, database, row_of, shown, shown_from, signer, take, take_from, tx, Fixture, GATEWAY,
};

const MAINNET: DeploymentNetwork = DeploymentNetwork::Mainnet;

fn record(db: &Database, tx_hash: &str) -> DbRecord {
    let conn = db.get().unwrap();
    get(&conn, shown(&conn), tx_hash).unwrap().expect("stored")
}

fn total(db: &Database) -> i64 {
    let conn = db.get().unwrap();
    count(&conn, shown(&conn)).unwrap()
}

/// What another reading of `rows` would change.
fn read_again(db: &Database, rows: &[RecordResource]) -> Page {
    let conn = db.get().unwrap();
    let feed = db.with_tx(|tx| crate::db::feeds::get_or_create(tx, GATEWAY, MAINNET));
    read_page(&conn, rows, &[], &feed.unwrap()).unwrap()
}

/// How many records another version of the app can read where this one could not.
fn try_again(db: &Database, app_version: &str) -> usize {
    let feed = db.with_tx(|tx| crate::db::feeds::get_or_create(tx, GATEWAY, MAINNET));
    let mut readable = 0;
    read_unreadable_again(db, &feed.unwrap(), app_version, |more| readable += more).unwrap();
    readable
}

/// The hashes of all records the filter lets through, read by pages of `limit`.
fn browse_all(db: &Database, filter: &BrowseFilter, limit: i64) -> Vec<String> {
    let conn = db.get().unwrap();
    let mut all = Vec::new();
    let mut after = None;
    loop {
        let page = browse(&conn, shown(&conn), filter, after, limit).unwrap();
        let Some(last) = page.last() else {
            return all;
        };
        after = Some((last.block_time, last.mirror_seq));
        all.extend(page.into_iter().map(|record| record.tx_hash));
    }
}

#[test]
fn what_a_record_says_about_itself_is_worked_out_here() {
    let (_dir, db) = database();
    let sealed = Fixture::sealed(b"a", &[[1; 32], [2; 32]])
        .replacing(&tx(9))
        .signed_by([7; 32]);
    take(&db, &[sealed.row(&tx(1), 100)]);

    let stored = record(&db, &tx(1));
    assert_eq!(stored.network, MAINNET);
    assert_eq!(stored.block_height, 100);
    assert_eq!(stored.block_time, block_time(100));
    assert_eq!(stored.kinds, kind::SEALED);
    assert_eq!(stored.item_count, 1);
    assert_eq!(stored.slot_count, 2);
    assert_eq!(stored.kem.as_deref(), Some("x25519"));
    assert_eq!(stored.signer_ed25519, Some(signer([7; 32])));
    assert_eq!(stored.supersedes_tx, Some(tx(9)));
    let conn = db.get().unwrap();
    let with_body = get_with_body(&conn, shown(&conn), &tx(1)).unwrap();
    assert_eq!(with_body, Some((stored, sealed.cbor())));

    // A disk may give back something else than was written.
    let damaged = Fixture::open(b"something else").cbor();
    let sql = "UPDATE record_body SET metadata_cbor = ?1";
    conn.execute(sql, [damaged]).unwrap();
    assert_eq!(get_with_body(&conn, shown(&conn), &tx(1)).unwrap(), None);
}

#[test]
fn a_signature_that_does_not_fit_the_record_makes_nobody_its_signer() {
    let (_dir, db) = database();
    let mut forged = Fixture::open(b"theirs").signed_by([7; 32]);
    forged.0.items = Fixture::open(b"mine").0.items;
    let both = {
        let mut record = forged.clone();
        let valid = record.clone().signed_by([8; 32]);
        record.0.sigs = valid.0.sigs;
        record
    };
    take(&db, &[forged.row(&tx(1), 1), both.row(&tx(2), 2)]);
    assert_eq!(record(&db, &tx(1)).signer_ed25519, None);
    assert_eq!(record(&db, &tx(2)).signer_ed25519, Some(signer([8; 32])));
}

#[test]
fn a_record_is_of_every_kind_that_its_files_are_of() {
    let (_dir, db) = database();
    let open = || Fixture::open(b"a");
    let sealed = || Fixture::sealed(b"b", &[[3; 32]]);
    let passphrase = || Fixture::sealed_with_a_passphrase(b"c");
    let unknown = || Fixture::sealed_with_an_unknown_kem(b"d");
    take(
        &db,
        &[
            open().row(&tx(1), 1),
            sealed().row(&tx(2), 2),
            passphrase().row(&tx(3), 3),
            unknown().row(&tx(4), 4),
            open().and(sealed()).and(passphrase()).row(&tx(5), 5),
            unknown().and(passphrase()).row(&tx(6), 6),
        ],
    );
    let found = |kind| {
        let filter = BrowseFilter {
            kind: Some(kind),
            ..BrowseFilter::default()
        };
        browse_all(&db, &filter, 2)
    };
    assert_eq!(found(kind::PUBLIC), [5, 1].map(tx));
    assert_eq!(found(kind::SEALED), [5, 2].map(tx));
    assert_eq!(found(kind::PASSPHRASE), [6, 5, 3].map(tx));
    assert_eq!(record(&db, &tx(4)).kinds, kind::UNKNOWN);
}

#[test]
fn rows_that_are_no_record_on_a_chain_do_not_stop_the_others() {
    let (_dir, db) = database();
    let good = Fixture::open(b"good");
    let without = |change: fn(&mut RecordResource)| {
        let mut row = good.row(&tx(9), 9);
        change(&mut row);
        row
    };
    let outcome = take(
        &db,
        &[
            without(|row| row.tx_hash = None),
            without(|row| row.block_height = None),
            without(|row| row.block_time = None),
            without(|row| row.metadata_cbor_base64 = "not base64!".into()),
            without(|row| row.metadata_cbor_base64 = "A".repeat(1 << 20)),
            good.row(&tx(1), 1),
        ],
    );
    assert_eq!(outcome.inserted, 1);
    assert_eq!(total(&db), 1);
}

#[test]
fn the_same_page_again_changes_nothing() {
    let (_dir, db) = database();
    let page = [
        Fixture::sealed(b"a", &[[1; 32]]).row(&tx(1), 1),
        Fixture::open(b"b").signed_by([7; 32]).row(&tx(2), 2),
    ];
    assert_eq!(take(&db, &page).inserted, 2);
    let before = (record(&db, &tx(1)), record(&db, &tx(2)));
    let read = read_again(&db, &page);
    assert_eq!(read.changes, []);
    assert_eq!(take(&db, &page), PageOutcome::default());
    assert_eq!((record(&db, &tx(1)), record(&db, &tx(2))), before);
}

#[test]
fn a_record_in_another_block_keeps_its_place_in_the_order_of_arrival() {
    let (_dir, db) = database();
    let moved = Fixture::open(b"a").signed_by([7; 32]);
    take(
        &db,
        &[
            moved.row(&tx(1), 10),
            Fixture::open(b"b").signed_by([7; 32]).row(&tx(2), 20),
        ],
    );
    let before = record(&db, &tx(1));
    crate::db::inbox::insert_match(
        &db.get().unwrap(),
        &crate::db::models::InboxMatch {
            mirror_seq: before.mirror_seq,
            item_idx: 0,
            slot_idx: 0,
            identity_id: "me".into(),
        },
    )
    .unwrap();

    let outcome = take(&db, &[moved.row(&tx(1), 30)]);
    assert_eq!((outcome.inserted, outcome.moved), (0, 1));
    let after = record(&db, &tx(1));
    assert_eq!(after.mirror_seq, before.mirror_seq);
    assert_eq!(after.block_height, 30);

    // Every list that is in the order of blocks has it in the new place.
    let of_signer = BrowseFilter {
        signer: Some(signer([7; 32])),
        ..BrowseFilter::default()
    };
    for filter in [BrowseFilter::default(), of_signer] {
        assert_eq!(browse_all(&db, &filter, 10), [tx(1), tx(2)]);
    }
    let conn = db.get().unwrap();
    let inbox = crate::db::inbox::page(&conn, shown(&conn), Default::default(), None, 10).unwrap();
    assert_eq!(inbox[0].record.block_time, block_time(30));
    let below = Some((block_time(30), after.mirror_seq));
    let next = crate::db::inbox::page(&conn, shown(&conn), Default::default(), below, 10).unwrap();
    assert_eq!(next, []);
}

#[test]
fn a_gateway_that_corrects_a_record_is_believed() {
    let (_dir, db) = database();
    let wrong = Fixture::sealed(b"wrong", &[[1; 32]]).signed_by([7; 32]);
    let right = Fixture::open(b"right").signed_by([8; 32]);
    take(&db, &[wrong.row(&tx(1), 1)]);
    let before = record(&db, &tx(1));
    let conn = db.get().unwrap();
    crate::db::inbox::insert_match(
        &conn,
        &crate::db::models::InboxMatch {
            mirror_seq: before.mirror_seq,
            item_idx: 0,
            slot_idx: 0,
            identity_id: "me".into(),
        },
    )
    .unwrap();

    assert_eq!(take(&db, &[right.row(&tx(1), 1)]).inserted, 1);
    let after = record(&db, &tx(1));
    assert_eq!(after.signer_ed25519, Some(signer([8; 32])));
    assert_eq!(after.kinds, kind::PUBLIC);
    // Every identity has yet to try what is in it now.
    assert!(after.mirror_seq > before.mirror_seq);
    let inbox = crate::db::inbox::page(&conn, shown(&conn), Default::default(), None, 10);
    assert_eq!(inbox.unwrap(), []);
    let by_file = |content: &[u8]| {
        let digest = cardanowall::hex::encode(&cardanowall::hash::sha256(content));
        crate::db::search::by_hash(&conn, shown(&conn), &digest)
            .unwrap()
            .len()
    };
    assert_eq!((by_file(b"wrong"), by_file(b"right")), (0, 1));

    // From a record that can be read to one that cannot, and back.
    take(&db, &[row_of(b"\xff", &tx(1), 1)]);
    assert_eq!(count(&conn, shown(&conn)).unwrap(), 0);
    take(&db, &[right.row(&tx(1), 1)]);
    assert_eq!(count(&conn, shown(&conn)).unwrap(), 1);
}

#[test]
fn what_one_gateway_says_is_not_in_the_way_of_another() {
    let (_dir, db) = database();
    let truth = Fixture::open(b"truth").signed_by([8; 32]);
    let lie = Fixture::open(b"lie").signed_by([7; 32]);
    let preprod = DeploymentNetwork::Preprod;
    let (hostile, test) = ("https://hostile.example", "https://test.example");
    take_from(
        &db,
        hostile,
        MAINNET,
        &[lie.row(&tx(1), 1), lie.row(&tx(66), 90)],
    );
    take_from(&db, test, preprod, &[lie.row(&tx(2), 1)]);

    take(&db, &[truth.row(&tx(1), 10), truth.row(&tx(2), 20)]);
    assert_eq!(
        browse_all(&db, &BrowseFilter::default(), 10),
        [tx(2), tx(1)]
    );
    let signer = |n| record(&db, &tx(n)).signer_ed25519.unwrap();
    assert_eq!((signer(1), signer(2)), (truth_signer(), truth_signer()));
    let conn = db.get().unwrap();
    assert_eq!(count(&conn, shown(&conn)).unwrap(), 2);
    let on_test = shown_from(&conn, test, preprod);
    let stored = get(&conn, on_test, &tx(2)).unwrap().unwrap();
    assert_eq!(stored.network, preprod);
}

fn truth_signer() -> String {
    signer([8; 32])
}

#[test]
fn of_what_a_page_says_twice_the_last_counts() {
    let (_dir, db) = database();
    let (truth, lie) = (
        Fixture::open(b"truth").row(&tx(1), 7),
        Fixture::open(b"lie").row(&tx(1), 7),
    );
    take(&db, std::slice::from_ref(&truth));
    take(&db, &[lie.clone(), truth.clone()]);
    let digest = || {
        db.get()
            .unwrap()
            .query_row("SELECT digest FROM record", [], |row| {
                row.get::<_, Vec<u8>>(0)
            })
            .unwrap()
    };
    let known = digest();
    take(&db, &[truth, lie]);
    assert_ne!(digest(), known);
}

#[test]
fn a_record_replaced_by_one_that_cannot_be_read_is_gone_and_told_of() {
    let (_dir, db) = database();
    take(&db, &[Fixture::open(b"a").row(&tx(1), 7)]);
    let unreadable = crate::fixtures::row_of(b"\xff", &tx(1), 7);
    assert_eq!(take(&db, std::slice::from_ref(&unreadable)).removed, 1);
    assert_eq!(total(&db), 0);
    assert_eq!(take(&db, &[unreadable]).removed, 0);
}

#[test]
fn two_readers_of_the_same_page_store_it_once() {
    let (_dir, db) = database();
    let page = [Fixture::open(b"a").row(&tx(1), 1)];
    // Both have worked out what is new before either writes.
    let read = || read_again(&db, &page);
    let (first, second) = (read(), read());
    let store = |page: &Page| db.with_tx(|tx| store_page(tx, page)).unwrap().inserted;
    assert_eq!((store(&first), store(&second)), (1, 0));
}

#[test]
fn an_unreadable_record_is_tried_again_by_another_version_only() {
    let (_dir, db) = database();
    let good = Fixture::sealed(b"a", &[[1; 32]]).signed_by([7; 32]);
    let page = [row_of(b"\xa1\x61v\x18\x63", &tx(1), 1), good.row(&tx(2), 2)];
    assert_eq!(take(&db, &page).inserted, 1);
    assert_eq!(total(&db), 1);
    // What is kept is not taken for something new on the next reading of the feed.
    let read = read_again(&db, &page);
    assert_eq!(read.changes, []);

    // As the next version finds it: a record it can read, where this one could not.
    db.get()
        .unwrap()
        .execute(
            "UPDATE unreadable_record SET metadata_cbor = ?1",
            params![Fixture::open(b"new").signed_by([8; 32]).cbor()],
        )
        .unwrap();
    assert_eq!(try_again(&db, "1.0.0"), 1);
    let stored = record(&db, &tx(1));
    assert_eq!(stored.signer_ed25519, Some(signer([8; 32])));
    // It arrived last, so every identity has yet to try it.
    assert!(stored.mirror_seq > record(&db, &tx(2)).mirror_seq);

    take(&db, &[row_of(b"\xff", &tx(3), 3)]);
    let make_readable = "UPDATE unreadable_record SET metadata_cbor = ?1";
    db.get()
        .unwrap()
        .execute(make_readable, params![Fixture::open(b"c").cbor()])
        .unwrap();
    assert_eq!(try_again(&db, "1.0.0"), 0);
    assert_eq!(try_again(&db, "1.0.1"), 1);
}

#[test]
fn a_record_that_can_be_read_now_is_stored_where_it_is_now() {
    let (_dir, db) = database();
    let (unreadable, readable) = (row_of(b"\xff", &tx(1), 5), Fixture::open(b"new"));
    take(&db, &[unreadable]);
    // It is in no list, so nobody hears of its move.
    assert_eq!(
        take(&db, &[row_of(b"\xff", &tx(1), 6)]),
        PageOutcome::default()
    );
    let conn = db.get().unwrap();
    conn.execute(
        "UPDATE unreadable_record SET metadata_cbor = ?1",
        params![readable.cbor()],
    )
    .unwrap();
    assert_eq!(try_again(&db, "1.0.0"), 1);
    let stored = record(&db, &tx(1));
    assert_eq!(stored.block_height, 6);
    // Trying again finds nothing to do, and leaves it as it is.
    assert_eq!(try_again(&db, "1.0.1"), 0);
    assert_eq!(record(&db, &tx(1)), stored);
}

#[test]
fn all_unreadable_records_are_tried_again_however_many() {
    let (_dir, db) = database();
    let rows: Vec<RecordResource> = (0..RETRY_BATCH as u32 * 2 + 1)
        .map(|n| row_of(b"\xff", &tx(n), 1))
        .collect();
    take(&db, &rows);
    db.get()
        .unwrap()
        .execute(
            "UPDATE unreadable_record SET metadata_cbor = ?1",
            params![Fixture::open(b"c").cbor()],
        )
        .unwrap();
    assert_eq!(try_again(&db, "1.0.1"), rows.len());
}

#[test]
fn pages_of_any_size_give_every_record_once_the_newest_block_first() {
    let (_dir, db) = database();
    // Several in one block, and they do not arrive in the order of the blocks.
    let heights = [5, 1, 9, 5, 5, 2, 9, 3];
    let rows: Vec<RecordResource> = heights
        .iter()
        .zip(0..)
        .map(|(height, n)| Fixture::open(&[n as u8]).row(&tx(n), *height))
        .collect();
    take(&db, &rows);
    let expected = [6, 2, 4, 3, 0, 7, 5, 1].map(tx);
    for limit in 1..=9 {
        assert_eq!(
            browse_all(&db, &BrowseFilter::default(), limit),
            expected,
            "by {limit}"
        );
    }
}

#[test]
fn the_explorer_narrows_by_any_of_its_filters_and_by_all_at_once() {
    let (_dir, db) = database();
    take(
        &db,
        &[
            Fixture::open(b"a").signed_by([1; 32]).row(&tx(1), 10),
            Fixture::sealed(b"b", &[[3; 32]])
                .signed_by([1; 32])
                .signed_by([2; 32])
                .row(&tx(2), 20),
            Fixture::sealed(b"c", &[[3; 32]])
                .signed_by([2; 32])
                .row(&tx(3), 30),
            Fixture::open(b"d").row(&tx(4), 40),
        ],
    );
    let all = BrowseFilter::default;
    let cases = [
        (
            BrowseFilter {
                kind: Some(kind::SEALED),
                ..all()
            },
            vec![3, 2],
        ),
        // Any of the signers, in either case.
        (
            BrowseFilter {
                signer: Some(signer([2; 32]).to_uppercase()),
                ..all()
            },
            vec![3, 2],
        ),
        (
            BrowseFilter {
                block_min: Some(20),
                block_max: Some(30),
                ..all()
            },
            vec![3, 2],
        ),
        (
            BrowseFilter {
                time_min: Some(block_time(30)),
                ..all()
            },
            vec![4, 3],
        ),
        (
            BrowseFilter {
                time_max: Some(block_time(10)),
                ..all()
            },
            vec![1],
        ),
        (
            BrowseFilter {
                kind: Some(kind::SEALED),
                signer: Some(signer([1; 32])),
                block_min: Some(5),
                block_max: Some(25),
                time_min: Some(block_time(20)),
                time_max: Some(block_time(20)),
            },
            vec![2],
        ),
    ];
    for (filter, expected) in cases {
        let expected: Vec<String> = expected.into_iter().map(tx).collect();
        assert_eq!(browse_all(&db, &filter, 1), expected, "{filter:?}");
    }
}

#[test]
fn the_depth_grows_with_the_gateways_chain_and_not_with_a_write_to_the_record() {
    let (_dir, db) = database();
    take(&db, &[Fixture::open(b"a").row(&tx(1), 100)]);
    assert_eq!(record(&db, &tx(1)).num_confirmations, 0);
    let tip = |base_url: &str, height| {
        db.with_tx(|tx| {
            let feed = crate::db::feeds::get_or_create(tx, base_url, MAINNET)?;
            let tip_height = Some(height);
            crate::db::feeds::advance(
                tx,
                &feed,
                &Feed {
                    tip_height,
                    ..feed.clone()
                },
            )
        })
        .unwrap();
        record(&db, &tx(1)).num_confirmations
    };
    assert_eq!(tip(GATEWAY, 100), 1);
    assert_eq!(tip(GATEWAY, 114), 15);
    // The gateway is behind the block it has just served.
    assert_eq!(tip(GATEWAY, 50), 0);
    // Another gateway may say what it likes.
    assert_eq!(tip("https://other.example", 9_000), 0);
}

#[test]
fn a_block_too_high_for_any_chain_is_no_block() {
    let (_dir, db) = database();
    let record = Fixture::open(b"a");
    let mut page = [record.row(&tx(1), 1), record.row(&tx(2), 1)];
    page[0].block_height = Some(u64::MAX);
    take(&db, &page);
    assert_eq!(browse_all(&db, &BrowseFilter::default(), 10), [tx(2)]);
    assert_eq!(height(12_000_000), Some(12_000_000));
    assert_eq!(height(i64::MAX as u64), None);
}

#[test]
fn a_scan_gets_only_sealed_records_of_its_range_in_the_order_of_arrival() {
    let (_dir, db) = database();
    let sealed = |n: u8| Fixture::sealed(&[n], &[[3; 32]]).row(&tx(n.into()), 100 - u64::from(n));
    take(
        &db,
        &[
            sealed(1),
            Fixture::open(b"open").row(&tx(50), 50),
            Fixture::sealed_with_a_passphrase(b"locked").row(&tx(51), 51),
            sealed(2),
            sealed(3),
            sealed(4),
        ],
    );
    let seq = |n: u32| record(&db, &tx(n)).mirror_seq;
    let conn = db.get().unwrap();
    let scan = |after, up_to, limit| {
        list_sealed_for_scan(&conn, after, up_to, limit)
            .unwrap()
            .into_iter()
            .map(|record| record.mirror_seq)
            .collect::<Vec<_>>()
    };
    assert_eq!(scan(0, seq(4), 10), [1, 2, 3, 4].map(seq));
    assert_eq!(scan(seq(1), seq(3), 10), [2, 3].map(seq));
    assert_eq!(scan(0, seq(4), 2), [1, 2].map(seq));
    assert_eq!(max_mirror_seq(&conn).unwrap(), Some(seq(4)));
}
