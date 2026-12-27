//! The Inbox: what is in it, in which order, and what the user does with it.

use super::*;
use crate::db::{contacts, Database};
use crate::fixtures::{
    contact, database, identity, key_of, shown, shown_from, signer, take, take_from, tx, Fixture,
    GATEWAY,
};
use crate::network::DeploymentNetwork;

/// Store a record signed by `signers`, with a match for each `(item, identity)`.
fn receive(db: &Database, n: u32, height: u64, signers: &[u8], matches: &[(i64, &str)]) {
    let record = signers
        .iter()
        .fold(Fixture::open(&n.to_be_bytes()), |record, seed| {
            record.signed_by([*seed; 32])
        });
    take(db, &[record.row(&tx(n), height)]);
    let conn = db.get().unwrap();
    let stored = records::get(&conn, shown(&conn), &tx(n)).unwrap().unwrap();
    for (item_idx, identity_id) in matches {
        insert_match(
            &conn,
            &InboxMatch {
                mirror_seq: stored.mirror_seq,
                item_idx: *item_idx,
                slot_idx: 0,
                identity_id: (*identity_id).to_string(),
            },
        )
        .unwrap();
    }
}

/// The hashes of all messages the filter lets through, read by pages of `limit`.
fn read_all(db: &Database, filter: InboxFilter<'_>, limit: i64) -> Vec<String> {
    let conn = db.get().unwrap();
    let mut all = Vec::new();
    let mut after = None;
    loop {
        let messages = page(&conn, shown(&conn), filter, after, limit).unwrap();
        let Some(last) = messages.last() else {
            return all;
        };
        after = Some((last.record.block_time, last.record.mirror_seq));
        all.extend(messages.into_iter().map(|message| message.record.tx_hash));
    }
}

fn dismissed() -> InboxFilter<'static> {
    InboxFilter {
        scope: InboxScope::Dismissed,
        ..InboxFilter::default()
    }
}

#[test]
fn pages_of_any_size_give_every_message_once_the_newest_block_first() {
    let (_dir, db) = database();
    // The older ones arrive last, as they do when an old gateway is connected.
    receive(&db, 1, 30, &[], &[(0, "me")]);
    receive(&db, 2, 50, &[], &[(0, "me"), (1, "me"), (0, "work")]);
    receive(&db, 3, 10, &[], &[(1, "work")]);
    receive(&db, 4, 30, &[], &[(0, "work"), (1, "me")]);
    receive(&db, 5, 60, &[], &[]);
    let of = |identity_id| InboxFilter {
        identity_id: Some(identity_id),
        ..InboxFilter::default()
    };
    for limit in 1..=5 {
        assert_eq!(
            read_all(&db, InboxFilter::default(), limit),
            [2, 4, 1, 3].map(tx),
            "by {limit}"
        );
        assert_eq!(read_all(&db, of("me"), limit), [2, 4, 1].map(tx));
        assert_eq!(read_all(&db, of("work"), limit), [2, 4, 3].map(tx));
    }
}

#[test]
fn the_place_of_the_open_message_is_known_when_the_list_has_it() {
    let (_dir, db) = database();
    receive(&db, 1, 30, &[], &[(0, "me")]);
    receive(&db, 2, 50, &[], &[(0, "me"), (0, "work")]);
    receive(&db, 3, 30, &[], &[(0, "work")]);
    receive(&db, 4, 60, &[], &[]);
    let conn = db.get().unwrap();
    let place = |n: u32, filter: InboxFilter<'_>| {
        let open = tx(n);
        let filter = InboxFilter {
            open: Some(&open),
            ..filter
        };
        open_place(&conn, shown(&conn), filter).unwrap()
    };
    let everything = InboxFilter::default();
    for message in page(&conn, shown(&conn), everything, None, 10).unwrap() {
        let record = &message.record;
        let filter = InboxFilter {
            open: Some(&record.tx_hash),
            ..everything
        };
        assert_eq!(
            open_place(&conn, shown(&conn), filter).unwrap(),
            Some((record.block_time, record.mirror_seq))
        );
    }
    // It is for another identity, is no message, was put away, or is not there at all.
    let of_me = InboxFilter {
        identity_id: Some("me"),
        ..everything
    };
    assert_eq!(place(3, of_me), None);
    assert_eq!(place(4, everything), None);
    assert_eq!(place(2, dismissed()), None);
    assert_eq!(place(9, everything), None);
    assert_eq!(open_place(&conn, shown(&conn), everything).unwrap(), None);
}

#[test]
fn a_message_names_everyone_it_is_for_or_only_the_one_asked_about() {
    let (_dir, db) = database();
    receive(&db, 1, 1, &[], &[(1, "work"), (0, "work"), (0, "me")]);
    let conn = db.get().unwrap();
    let recipients = |identity_id| {
        let filter = InboxFilter {
            identity_id,
            ..InboxFilter::default()
        };
        page(&conn, shown(&conn), filter, None, 10).unwrap()[0]
            .recipients
            .iter()
            .map(|r| (r.item_idx, r.identity_id.clone()))
            .collect::<Vec<_>>()
    };
    let named = |list: &[(i64, &str)]| {
        list.iter()
            .map(|(item, id)| (*item, (*id).to_string()))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        recipients(None),
        named(&[(0, "me"), (0, "work"), (1, "work")])
    );
    assert_eq!(recipients(Some("work")), named(&[(0, "work"), (1, "work")]));
}

#[test]
fn the_sender_is_the_signer_the_user_knows_best() {
    let (_dir, db) = database();
    let conn = db.get().unwrap();
    crate::db::identities::reconcile(&conn, &[identity([1; 32])]).unwrap();
    let mut contact = crate::db::models::Contact {
        ed25519_pub: signer([2; 32]),
        label: "Bob".into(),
        fingerprint: "f".into(),
        x25519_recipient: None,
        xwing_recipient: None,
        verified_via: None,
        verified_at: None,
        notes: None,
        added_at: 1,
    };
    crate::db::contacts::upsert(&conn, &contact).unwrap();
    contact.ed25519_pub = signer([5; 32]);
    contact.label = "Eve".into();
    crate::db::contacts::upsert(&conn, &contact).unwrap();
    contact.ed25519_pub = signer([6; 32]);
    contact.label = "Carol".into();
    contact.verified_via = Some("in_person".into());
    crate::db::contacts::upsert(&conn, &contact).unwrap();

    receive(&db, 1, 50, &[3, 2, 1], &[(0, "me")]);
    receive(&db, 2, 40, &[3, 2, 5], &[(0, "me")]);
    receive(&db, 3, 30, &[4, 3], &[(0, "me")]);
    receive(&db, 4, 20, &[], &[(0, "me")]);
    receive(&db, 5, 10, &[2, 6], &[(0, "me")]);
    let senders: Vec<_> = page(&conn, shown(&conn), InboxFilter::default(), None, 10)
        .unwrap()
        .into_iter()
        .map(|message| message.sender)
        .collect();
    let sender = |seed: u8, is_self, label: Option<&str>| {
        Some(InboxSender {
            ed25519_pub: signer([seed; 32]),
            is_self,
            contact_label: label.map(str::to_string),
            is_checked: label == Some("Carol"),
        })
    };
    assert_eq!(
        senders,
        [
            sender(1, true, None),
            sender(2, false, Some("Bob")),
            sender(4, false, None),
            None,
            sender(6, false, Some("Carol")),
        ]
    );
}

#[test]
fn read_and_dismissed_are_marks_of_the_message_and_survive_new_records() {
    let (dir, db) = database();
    receive(&db, 1, 10, &[], &[(0, "me"), (0, "work")]);
    receive(&db, 2, 20, &[], &[(0, "me")]);
    let conn = db.get().unwrap();
    assert_eq!(unread_count(&conn, shown(&conn)).unwrap(), 2);

    mark_read(
        &conn,
        shown(&conn),
        &key_of(&conn, shown(&conn), &tx(1)),
        true,
    )
    .unwrap();
    assert_eq!(unread_count(&conn, shown(&conn)).unwrap(), 1);
    let unread = InboxFilter {
        unread_only: true,
        ..InboxFilter::default()
    };
    assert_eq!(read_all(&db, unread, 10), [tx(2)]);
    // The one that is open stays where it is, until it is dismissed.
    let open = tx(1);
    let unread = InboxFilter {
        open: Some(&open),
        ..unread
    };
    assert_eq!(read_all(&db, unread, 10), [2, 1].map(tx));

    mark_dismissed(
        &conn,
        shown(&conn),
        &key_of(&conn, shown(&conn), &tx(1)),
        true,
    )
    .unwrap();
    assert_eq!(read_all(&db, InboxFilter::default(), 10), [tx(2)]);
    assert_eq!(read_all(&db, unread, 10), [tx(2)]);
    assert_eq!(read_all(&db, dismissed(), 10), [tx(1)]);

    // The records are read again from nothing, for instance after damage.
    drop(conn);
    drop(db);
    let records = dir.path().join("records.db");
    crate::fixtures::wait_until_closed(&records);
    std::fs::remove_file(records).unwrap();
    let db = Database::open(dir.path()).unwrap();
    receive(&db, 2, 20, &[], &[(0, "me")]);
    receive(&db, 1, 10, &[], &[(0, "me")]);
    assert_eq!(read_all(&db, InboxFilter::default(), 10), [tx(2)]);
    let conn = db.get().unwrap();
    assert_eq!(unread_count(&conn, shown(&conn)).unwrap(), 1);
    mark_dismissed(
        &conn,
        shown(&conn),
        &key_of(&conn, shown(&conn), &tx(1)),
        false,
    )
    .unwrap();
    let messages = page(&conn, shown(&conn), InboxFilter::default(), None, 10).unwrap();
    assert!(messages[1].read);
}

#[test]
fn a_mark_that_is_changed_is_newer_than_it_was_whatever_the_clock_says() {
    let (_dir, db) = database();
    receive(&db, 1, 10, &[], &[(0, "me")]);
    let conn = db.get().unwrap();
    mark_read(
        &conn,
        shown(&conn),
        &key_of(&conn, shown(&conn), &tx(1)),
        true,
    )
    .unwrap();
    // It came from a device whose clock is ahead.
    let ahead = now_secs() + 3600;
    conn.execute("UPDATE inbox_mark SET read_set_at = ?1", [ahead])
        .unwrap();
    mark_read(
        &conn,
        shown(&conn),
        &key_of(&conn, shown(&conn), &tx(1)),
        false,
    )
    .unwrap();
    let set_at = "SELECT read_set_at FROM inbox_mark";
    let set_at: i64 = conn.query_row(set_at, [], |row| row.get(0)).unwrap();
    assert!(set_at > ahead);
}

#[test]
fn a_blocked_sender_is_nowhere_until_unblocked() {
    let (_dir, db) = database();
    receive(&db, 1, 10, &[7], &[(0, "me")]);
    // Blocked even as the second of two signers.
    receive(&db, 2, 20, &[8, 7], &[(0, "me")]);
    receive(&db, 3, 30, &[8], &[(0, "me")]);
    receive(&db, 4, 40, &[7], &[]);
    let conn = db.get().unwrap();
    mark_dismissed(
        &conn,
        shown(&conn),
        &key_of(&conn, shown(&conn), &tx(1)),
        true,
    )
    .unwrap();
    let seq = |n| {
        records::get(&conn, shown(&conn), &tx(n))
            .unwrap()
            .unwrap()
            .mirror_seq
    };

    let block = |blocked| block_sender(&conn, &signer([7; 32]).to_uppercase(), blocked).unwrap();
    assert!(block(true));
    assert!(!block(true));
    assert_eq!(read_all(&db, InboxFilter::default(), 10), [tx(3)]);
    assert_eq!(read_all(&db, dismissed(), 10), Vec::<String>::new());
    assert_eq!(unread_count(&conn, shown(&conn)).unwrap(), 1);
    assert_eq!(news(&conn, shown(&conn), seq(2), 0).unwrap(), None);
    assert!(news(&conn, shown(&conn), seq(3), 0).unwrap().is_some());
    let blocked = list_blocked_senders(&conn, shown(&conn)).unwrap();
    assert_eq!(blocked.len(), 1);
    assert_eq!(blocked[0].ed25519_pub, signer([7; 32]));
    // Of the four records, the two that are messages.
    assert_eq!(blocked[0].hidden_count, 2);

    // What they sign later is left out as well.
    receive(&db, 5, 50, &[7], &[(0, "me")]);
    assert_eq!(read_all(&db, InboxFilter::default(), 10), [tx(3)]);

    block_sender(&conn, &signer([7; 32]), false).unwrap();
    assert_eq!(read_all(&db, InboxFilter::default(), 10), [5, 3, 2].map(tx));
    assert_eq!(read_all(&db, dismissed(), 10), [tx(1)]);
}

#[test]
fn a_read_or_dismissed_message_is_not_new() {
    let (_dir, db) = database();
    receive(&db, 1, 10, &[], &[(0, "me")]);
    receive(&db, 2, 20, &[], &[(0, "me")]);
    let conn = db.get().unwrap();
    let seq = |n| {
        records::get(&conn, shown(&conn), &tx(n))
            .unwrap()
            .unwrap()
            .mirror_seq
    };
    assert!(news(&conn, shown(&conn), seq(1), 0).unwrap().is_some());
    mark_read(
        &conn,
        shown(&conn),
        &key_of(&conn, shown(&conn), &tx(1)),
        true,
    )
    .unwrap();
    mark_dismissed(
        &conn,
        shown(&conn),
        &key_of(&conn, shown(&conn), &tx(2)),
        true,
    )
    .unwrap();
    assert_eq!(news(&conn, shown(&conn), seq(1), 0).unwrap(), None);
    assert_eq!(news(&conn, shown(&conn), seq(2), 0).unwrap(), None);
}

#[test]
fn an_identity_received_every_message_it_can_open_once() {
    let (_dir, db) = database();
    receive(&db, 1, 10, &[], &[(0, "me"), (1, "me"), (1, "work")]);
    receive(&db, 2, 11, &[], &[(0, "me")]);
    let conn = db.get().unwrap();
    mark_dismissed(
        &conn,
        shown(&conn),
        &key_of(&conn, shown(&conn), &tx(2)),
        true,
    )
    .unwrap();
    let count = |id| count_for_identity(&conn, shown(&conn), id).unwrap();
    assert_eq!((count("me"), count("work"), count("nobody")), (2, 1, 0));
}

#[test]
fn a_message_from_another_gateway_is_not_shown_counted_or_new() {
    let (_dir, db) = database();
    receive(&db, 1, 10, &[], &[(0, "me")]);
    let conn = db.get().unwrap();
    let mainnet = DeploymentNetwork::Mainnet;
    let other = "https://other.example";
    let page_of = |shown| page(&conn, shown, InboxFilter::default(), None, 10).unwrap();
    // Nothing was read from it yet, and then not this message.
    for rows in [vec![], vec![Fixture::open(b"x").row(&tx(9), 9)]] {
        take_from(&db, other, mainnet, &rows);
        let shown = shown_from(&conn, other, mainnet);
        assert_eq!(page_of(shown), []);
        assert_eq!(unread_count(&conn, shown).unwrap(), 0);
        assert_eq!(count_for_identity(&conn, shown, "me").unwrap(), 0);
    }

    // The same message again, from the other one.
    let message = Fixture::open(&1_u32.to_be_bytes());
    take_from(&db, other, mainnet, &[message.row(&tx(1), 10)]);
    let elsewhere = shown_from(&conn, other, mainnet);
    let news_from = |shown| {
        let record = records::get(&conn, shown, &tx(1)).unwrap().unwrap();
        news(&conn, shown, record.mirror_seq, 0).unwrap().is_some()
    };
    let here = shown_from(&conn, GATEWAY, mainnet);
    assert!(news_from(here) && !news_from(elsewhere));
    // Nor is there anything to tell of what the user would not find in the list.
    let brought_here = records::get(&conn, here, &tx(1)).unwrap().unwrap();
    let told = news(&conn, elsewhere, brought_here.mirror_seq, 0).unwrap();
    assert_eq!(told, None);
}

#[test]
fn what_one_gateway_says_of_a_transaction_does_not_hide_what_another_says() {
    let (_dir, db) = database();
    let mainnet = DeploymentNetwork::Mainnet;
    let liar = "https://liar.example";
    receive(&db, 1, 10, &[], &[(0, "me")]);
    let conn = db.get().unwrap();
    let here = shown(&conn);
    let seq = |shown| {
        let record = records::get(&conn, shown, &tx(1)).unwrap().unwrap();
        record.mirror_seq
    };
    let match_at = |mirror_seq| InboxMatch {
        mirror_seq,
        item_idx: 0,
        slot_idx: 0,
        identity_id: "me".into(),
    };
    take_from(&db, liar, mainnet, &[Fixture::open(b"lie").row(&tx(1), 10)]);
    let there = shown_from(&conn, liar, mainnet);
    insert_match(&conn, &match_at(seq(there))).unwrap();
    assert!(news(&conn, here, seq(here), 0).unwrap().is_some());
    assert_eq!(
        mark_dismissed(&conn, there, &key_of(&conn, there, &tx(1)), true).unwrap(),
        Some(true)
    );
    // A message is unread until it is marked.
    assert_eq!(
        mark_read(&conn, here, &key_of(&conn, here, &tx(1)), false).unwrap(),
        Some(false)
    );
    assert_eq!(
        mark_read(&conn, there, &key_of(&conn, there, &tx(1)), true).unwrap(),
        Some(true)
    );
    // The same again is no change that anybody has to hear of.
    assert_eq!(
        mark_read(&conn, there, &key_of(&conn, there, &tx(1)), true).unwrap(),
        Some(false)
    );
    assert!(news(&conn, here, seq(here), 0).unwrap().is_some());
    assert_eq!(unread_count(&conn, here).unwrap(), 1);

    // A gateway that tells the truth has the marks that were made on it elsewhere.
    let honest = "https://honest.example";
    let truth = Fixture::open(&1_u32.to_be_bytes()).row(&tx(1), 10);
    take_from(&db, honest, mainnet, &[truth]);
    let other = shown_from(&conn, honest, mainnet);
    insert_match(&conn, &match_at(seq(other))).unwrap();
    assert_eq!(unread_count(&conn, other).unwrap(), 1);
    mark_read(&conn, here, &key_of(&conn, here, &tx(1)), true).unwrap();
    assert_eq!(unread_count(&conn, other).unwrap(), 0);
    // And there is nothing to mark on one that does not know the transaction.
    let unknown = RecordKey {
        tx_hash: tx(2),
        ..key_of(&conn, other, &tx(1))
    };
    assert_eq!(mark_read(&conn, other, &unknown, true).unwrap(), None);
    // Nor on another record than the one that was shown.
    let of_the_liar = key_of(&conn, there, &tx(1));
    assert_eq!(mark_read(&conn, other, &of_the_liar, true).unwrap(), None);
}

#[test]
fn a_blocked_sender_hides_what_is_there_from_this_gateway() {
    let (_dir, db) = database();
    receive(&db, 1, 10, &[7], &[(0, "me")]);
    let conn = db.get().unwrap();
    block_sender(&conn, &signer([7; 32]), true).unwrap();
    let mainnet = DeploymentNetwork::Mainnet;
    let hidden = |shown| list_blocked_senders(&conn, shown).unwrap()[0].hidden_count;
    let elsewhere = shown_from(&conn, "https://other.example", mainnet);
    assert_eq!((hidden(shown(&conn)), hidden(elsewhere)), (1, 0));
}

#[test]
fn a_match_has_the_place_that_its_record_has_when_it_is_stored() {
    let (_dir, db) = database();
    receive(&db, 1, 10, &[], &[]);
    receive(&db, 2, 20, &[], &[(0, "me")]);
    let conn = db.get().unwrap();
    let found = InboxMatch {
        mirror_seq: records::get(&conn, shown(&conn), &tx(1))
            .unwrap()
            .unwrap()
            .mirror_seq,
        item_idx: 0,
        slot_idx: 0,
        identity_id: "me".into(),
    };
    // It moves to another block between being tried and being stored.
    receive(&db, 1, 30, &[], &[]);
    insert_match(&conn, &found).unwrap();
    assert_eq!(read_all(&db, InboxFilter::default(), 1), [1, 2].map(tx));
    // Or it goes.
    take(&db, &[Fixture::open(b"other").row(&tx(1), 30)]);
    insert_match(&conn, &found).unwrap();
    assert_eq!(read_all(&db, InboxFilter::default(), 1), [tx(2)]);
}

#[test]
fn a_search_finds_messages_by_who_signed_them_and_by_their_transaction() {
    let (_dir, db) = database();
    receive(&db, 1, 10, &[1], &[(0, "me")]);
    receive(&db, 2, 20, &[2], &[(0, "me")]);
    receive(&db, 3, 30, &[9, 1], &[(0, "me")]);
    receive(&db, 4, 40, &[], &[(0, "me")]);
    let conn = db.get().unwrap();
    for (seed, label) in [(1, "Алиса Иванова"), (2, "Bob")] {
        contacts::upsert(&conn, &contact([seed; 32], label)).unwrap();
    }
    let found = |typed: &str| {
        let sought = Sought::read(&conn, typed).unwrap();
        let filter = InboxFilter {
            sought: sought.as_ref(),
            ..InboxFilter::default()
        };
        read_all(&db, filter, 1)
    };
    // Any of the signers, whatever the case of the letters is.
    assert_eq!(found(" алиса"), [3, 1].map(tx));
    assert_eq!(found("BOB"), [tx(2)]);
    assert_eq!(found(&signer([9; 32])[..10].to_uppercase()), [tx(3)]);
    assert_eq!(found(&tx(4)[..12]), [tx(4)]);
    assert_eq!(found("nobody"), [""; 0]);
    // A pattern is only text.
    assert_eq!(found("*"), [""; 0]);
    assert_eq!(found("  "), [4, 3, 2, 1].map(tx));
}
