//! How long the first page of each list takes when there is a lot in it.
//!
//! It measures time, so it is not run with the others:
//! `cargo test --lib -- --ignored --nocapture first_pages`.

use std::time::{Duration, Instant};

use rusqlite::{Connection, ToSql};

use super::inbox::{self, InboxFilter, InboxScope};
use super::records::{self, BrowseFilter};
use super::sent::{self, SentSought};
use super::sought::Sought;
use super::{identities, search};
use crate::fixtures;

const RECORDS: i64 = 100_000;
const PAGE: i64 = 100;
const LIMIT: Duration = Duration::from_millis(100);

/// Every tenth record is a message in the user's Inbox, sealed to one of two
/// identities and read already; every tenth other one is signed by one of them, and
/// half of those were published from here.
fn fill(conn: &Connection, ids: [&str; 2], signers: [&str; 2]) {
    let steps: [(&str, &[&dyn ToSql]); 8] = [
        (
            "INSERT INTO feed (id, base_url, network) SELECT 1, 'https://gateway.test', 'mainnet'",
            &[],
        ),
        (
            "INSERT INTO record (mirror_seq, feed_id, tx_hash, block_height, block_time, \
                                 kinds, item_count, slot_count, digest) \
             SELECT i, 1, printf('%064x', i), i, 1700000000 + 20 * i, 1 + i % 2, 1, 1, \
                    CAST(printf('%032d', i) AS BLOB) \
             FROM n",
            &[],
        ),
        (
            "INSERT INTO record_body SELECT i, zeroblob(400) FROM n",
            &[],
        ),
        (
            "INSERT INTO record_signer \
             SELECT i, 0, CASE i % 20 WHEN 0 THEN ?1 WHEN 10 THEN ?2 \
                                      ELSE printf('%064x', i % 500) END, 1700000000 + 20 * i \
             FROM n",
            &[&signers[0], &signers[1]],
        ),
        (
            "INSERT INTO record_hash SELECT i, 0, 'sha2-256', printf('%064x', i * 7919) FROM n",
            &[],
        ),
        (
            "INSERT INTO inbox_match \
             SELECT i, 0, 0, CASE i % 20 WHEN 5 THEN ?1 ELSE ?2 END, 1, 1700000000 + 20 * i \
             FROM n WHERE i % 10 = 5",
            &[&ids[0], &ids[1]],
        ),
        (
            "INSERT INTO inbox_mark \
             SELECT printf('%064x', i), CAST(printf('%032d', i) AS BLOB), 1, 0, 1700000000, 0 \
             FROM n WHERE i % 10 = 5",
            &[],
        ),
        (
            "INSERT INTO sent (poe_id, network, tx_hash, status, created_at, item_count, record_sha256) \
             SELECT 'poe-' || i, 'mainnet', printf('%064x', i), 'confirmed', \
                    1700000000 + 20 * i, 1, printf('%064x', i) \
             FROM n WHERE i % 20 = 0",
            &[],
        ),
    ];
    for (step, values) in steps {
        let step = format!(
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < {RECORDS}) \
             {step}"
        );
        conn.execute(&step, values).expect(&step);
    }
}

#[test]
#[ignore = "measures time"]
fn first_pages_come_quickly_from_a_large_database() {
    let (_dir, db) = fixtures::database();
    let mine = [fixtures::identity([1; 32]), fixtures::identity([2; 32])];
    let conn = db.get().unwrap();
    identities::reconcile(&conn, &mine).unwrap();
    let ids = [mine[0].identity_id.as_str(), mine[1].identity_id.as_str()];
    let signers = [fixtures::signer([1; 32]), fixtures::signer([2; 32])];
    fill(&conn, ids, [&signers[0], &signers[1]]);
    let shown = fixtures::shown(&conn);

    let everything = BrowseFilter::default();
    let by_signer = BrowseFilter {
        signer: Some(signers[0].clone()),
        ..BrowseFilter::default()
    };
    let no_such_block = BrowseFilter {
        block_max: Some(0),
        ..BrowseFilter::default()
    };
    let inbox = |identity_id, unread_only| InboxFilter {
        scope: InboxScope::Inbox,
        unread_only,
        open: None,
        identity_id,
        sought: None,
    };
    // A name nobody has, which every row has to be compared with.
    let nobody = Sought::read(&conn, "nobody").unwrap().unwrap();
    let pages: [(&str, usize, &dyn Fn() -> usize); 11] = [
        ("Explorer", 100, &|| {
            records::browse(&conn, shown, &everything, None, PAGE)
                .unwrap()
                .len()
        }),
        ("Explorer, one signer", 100, &|| {
            records::browse(&conn, shown, &by_signer, None, PAGE)
                .unwrap()
                .len()
        }),
        ("Explorer, nothing fits", 0, &|| {
            records::browse(&conn, shown, &no_such_block, None, PAGE)
                .unwrap()
                .len()
        }),
        ("Inbox", 100, &|| {
            inbox::page(&conn, shown, inbox(None, false), None, PAGE)
                .unwrap()
                .len()
        }),
        ("Inbox, one identity", 100, &|| {
            inbox::page(&conn, shown, inbox(Some(ids[0]), false), None, PAGE)
                .unwrap()
                .len()
        }),
        ("Inbox, unread of all read", 0, &|| {
            inbox::page(&conn, shown, inbox(None, true), None, PAGE)
                .unwrap()
                .len()
        }),
        ("Inbox, a search that finds nothing", 0, &|| {
            let filter = InboxFilter {
                sought: Some(&nobody),
                ..inbox(None, false)
            };
            inbox::page(&conn, shown, filter, None, PAGE).unwrap().len()
        }),
        ("Sent, a search that finds nothing", 0, &|| {
            let sought = SentSought {
                sought: &nobody,
                identities: "[]",
            };
            sent::page(&conn, shown, Some(sought), None, PAGE)
                .unwrap()
                .len()
        }),
        ("unread count", 0, &|| {
            usize::try_from(inbox::unread_count(&conn, shown).unwrap()).unwrap()
        }),
        ("Sent", 100, &|| {
            sent::page(&conn, shown, None, None, PAGE).unwrap().len()
        }),
        ("by a content hash", 1, &|| {
            search::by_hash(&conn, shown, &format!("{:064x}", 7919 * 5000))
                .unwrap()
                .len()
        }),
    ];
    let mut slow = Vec::new();
    for (name, rows, read) in pages {
        let start = Instant::now();
        assert_eq!(read(), rows, "{name}");
        let took = start.elapsed();
        println!("{name}: {took:?}");
        if took > LIMIT {
            slow.push(name);
        }
    }
    assert!(slow.is_empty(), "slower than {LIMIT:?}: {slow:?}");
}
