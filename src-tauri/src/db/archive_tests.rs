//! What an archive brings from one device to another, and what it leaves as it is.

use tempfile::TempDir;

use super::*;
use crate::db::drafts::DraftMode;
use crate::db::models::SentRow;
use crate::db::publications::{HowPublished, Wish};
use crate::db::{identities, providers};
use crate::fixtures::{self, database, tx};
use crate::network::DeploymentNetwork;

/// What is on the device with `db`, as the other one gets it.
fn archived(db: &Database) -> ArchivedData {
    let mut data = db.archive().unwrap();
    let bytes = data.bytes().unwrap();
    ArchivedData::read(&*bytes, bytes.len()).unwrap()
}

fn merged(from: &Database, into: &Database) -> Merged {
    into.merge(&mut archived(from), &Choices::default())
        .unwrap()
}

/// Whether anything was new or changed.
fn is_nothing(merged: &Merged) -> bool {
    let known = Merged {
        gateways: merged.gateways.clone(),
        ..Merged::default()
    };
    *merged == known && merged.gateways.iter().all(|gateway| !gateway.is_new)
}

/// `read` and `dismissed`, each with the moment it was set.
fn mark(db: &Database, message: u32, read: (bool, i64), dismissed: (bool, i64)) {
    let digest = [0_u8; 32];
    db.get()
        .unwrap()
        .execute(
            "INSERT OR REPLACE INTO inbox_mark \
               (tx_hash, digest, read, read_set_at, dismissed, dismissed_set_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                tx(message),
                digest,
                read.0,
                read.1,
                dismissed.0,
                dismissed.1
            ],
        )
        .unwrap();
}

/// Every mark: the message, whether it is read and whether it is dismissed.
fn marks(db: &Database) -> Vec<(String, bool, bool)> {
    let conn = db.get().unwrap();
    let mut all = conn
        .prepare("SELECT tx_hash, read, dismissed FROM inbox_mark ORDER BY tx_hash")
        .unwrap();
    let rows = all
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .unwrap();
    rows.collect::<rusqlite::Result<_>>().unwrap()
}

fn begin(db: &Database, id: &str, what: &str, draft: Option<&str>) {
    begin_all(db, id, &[what], draft);
}

fn begin_all(db: &Database, id: &str, whats: &[&str], draft: Option<&str>) {
    let publication = publications::Publication {
        draft_id: draft.map(str::to_string),
        ..fixtures::publication(id, "g")
    };
    let part = |what: &&str| publications::NewPart {
        what: (*what).to_string(),
        ..fixtures::part(1)
    };
    let parts: Vec<_> = whats.iter().map(part).collect();
    let begun = publications::insert(&mut db.get().unwrap(), &publication, &parts, None);
    assert_eq!(begun.unwrap(), publications::Inserted::Yes);
}

/// A record in Sent whose bytes have this digest.
fn record(poe_id: &str, status: &str, sha256: &str) -> SentRow {
    SentRow {
        record_sha256: sha256.to_string(),
        ..fixtures::sent(poe_id, status)
    }
}

/// The only part of the publication `id` becomes the record `poe_id`.
fn finish(db: &Database, id: &str, poe_id: &str) {
    let conn = db.get().unwrap();
    sent::insert(&conn, &record(poe_id, "submitting", "a")).unwrap();
    publications::end_part(&conn, id, 0, poe_id).unwrap();
}

/// The publications that are not finished, with what the user wants with each.
fn under_way(db: &Database) -> Vec<(String, Wish)> {
    let all = publications::list(&db.get().unwrap()).unwrap();
    all.into_iter().map(|one| (one.id, one.wish)).collect()
}

fn draft_ids(db: &Database) -> Vec<String> {
    let all = drafts::list(&db.get().unwrap()).unwrap();
    all.into_iter().map(|draft| draft.id).collect()
}

fn gateway(db: &Database, id: &str, address: &str, is_active: bool) {
    gateway_with(db, id, address, None, is_active);
}

fn gateway_with(db: &Database, id: &str, address: &str, account: Option<&str>, is_active: bool) {
    let gateway = Provider {
        base_url: address.to_string(),
        account: account.map(str::to_string),
        ..fixtures::provider(id, is_active)
    };
    providers::insert(&db.get().unwrap(), &gateway).unwrap();
}

/// Two devices, each with the active gateway `g`.
fn devices() -> ((TempDir, Database), (TempDir, Database)) {
    let (here, there) = (database(), database());
    for (_, db) in [&here, &there] {
        gateway(db, "g", "https://gateway.example", true);
    }
    (here, there)
}

#[test]
fn another_device_gets_everything_once() {
    let ((_a, from), (_b, into)) = (database(), database());
    let identity = fixtures::identity([7; 32]);
    let conn = from.get().unwrap();
    gateway(&from, "g", "https://gateway.example", true);
    identities::reconcile(&conn, std::slice::from_ref(&identity)).unwrap();
    contacts::upsert(&conn, &fixtures::contact([1; 32], "Ann")).unwrap();
    crate::db::inbox::block_sender(&conn, &fixtures::signer([2; 32]), true).unwrap();
    drafts::upsert(&conn, &fixtures::draft("d")).unwrap();
    drafts::upsert(&conn, &fixtures::draft("begun")).unwrap();
    drop(conn);
    mark(&from, 1, (true, 5), (false, 0));
    begin(&from, "ended", "a batch", None);
    let row = SentRow {
        provider_id: Some("g".to_string()),
        identity_id: Some(identity.identity_id.clone()),
        record_cbor: Some(vec![1, 2, 3]),
        ..record("poe", "confirming", "a")
    };
    sent::insert(&from.get().unwrap(), &row).unwrap();
    let leaves = [tx(1), tx(2)];
    sent::set_merkle_leaves(&from.get().unwrap(), "poe", &leaves).unwrap();
    publications::end_part(&from.get().unwrap(), "ended", 0, "poe").unwrap();
    begin(&from, "open", "a file", Some("begun"));

    identities::reconcile(&into.get().unwrap(), std::slice::from_ref(&identity)).unwrap();
    let first = merged(&from, &into);
    let expected = Merged {
        contacts: 1,
        blocked_senders: 1,
        marks: 1,
        sent: 1,
        publications: 1,
        drafts: 2,
        gateways: vec![ArchivedGateway {
            archived_id: "g".to_string(),
            id: "g".to_string(),
            label: "Provider g".to_string(),
            base_url: "https://gateway.example".to_string(),
            is_new: true,
        }],
        ..Merged::default()
    };
    assert_eq!(first, expected);
    let conn = into.get().unwrap();
    assert_eq!(
        contacts::list(&conn).unwrap(),
        [fixtures::contact([1; 32], "Ann")]
    );
    assert_eq!(sent::get(&conn, "poe").unwrap(), Some(row));
    assert_eq!(sent::merkle_leaves(&conn, "poe").unwrap(), leaves);
    let before = publications::published_before(&conn, ["a batch"].into_iter()).unwrap();
    assert_eq!(before.unwrap().id, "poe");
    assert_eq!(draft_ids(&into), ["begun", "d"]);
    // What became of it since, nobody here can tell.
    assert_eq!(under_way(&into), [("open".to_string(), Wish::Unknown)]);
    assert_eq!(marks(&into), [(tx(1), true, false)]);
    assert!(providers::active(&conn).unwrap().is_some());

    assert!(is_nothing(&merged(&from, &into)));
}

#[test]
fn what_is_this_devices_own_stays_here() {
    let (_dir, db) = database();
    let conn = db.get().unwrap();
    let gateway = Provider {
        api_key_ref: Some("the-name-in-the-keychain".to_string()),
        capabilities_json: Some("what-it-can".to_string()),
        ..fixtures::provider("g", true)
    };
    providers::insert(&conn, &gateway).unwrap();
    providers::note_unused_key(&conn, "an-old-name").unwrap();
    drop(conn);
    let mut data = db.archive().unwrap();
    let bytes = data.bytes().unwrap().to_vec();
    for own in ["the-name-in-the-keychain", "what-it-can", "an-old-name"] {
        let is_there = bytes.windows(own.len()).any(|part| part == own.as_bytes());
        assert!(!is_there, "{own}");
    }
}

#[test]
fn looking_at_an_archive_changes_nothing() {
    let ((_a, from), (_b, into)) = (database(), database());
    let known = fixtures::contact([1; 32], "Ann");
    let other = Contact {
        label: "Anna".to_string(),
        ..known.clone()
    };
    contacts::upsert(&into.get().unwrap(), &known).unwrap();
    contacts::upsert(&from.get().unwrap(), &other).unwrap();
    contacts::upsert(&from.get().unwrap(), &fixtures::contact([2; 32], "Ben")).unwrap();
    let mut data = archived(&from);
    let (would, conflicts) = into.compare(&mut data, &Choices::default()).unwrap();
    assert_eq!(would.contacts, 1);
    let conflict = ContactConflict {
        here: known.clone(),
        archived: other,
    };
    assert_eq!(conflicts, [conflict]);
    assert_eq!(contacts::list(&into.get().unwrap()).unwrap(), [known]);
}

#[test]
fn a_contact_who_is_different_is_taken_only_if_the_user_says_so() {
    let ((_a, from), (_b, into)) = (database(), database());
    let known = fixtures::contact([1; 32], "Ann");
    let other = Contact {
        label: "Anna".to_string(),
        x25519_recipient: None,
        ..known.clone()
    };
    contacts::upsert(&into.get().unwrap(), &known).unwrap();
    contacts::upsert(&from.get().unwrap(), &other).unwrap();
    assert!(is_nothing(&merged(&from, &into)));
    let get = |key: &str| contacts::get(&into.get().unwrap(), key).unwrap().unwrap();
    assert_eq!(get(&known.ed25519_pub), known);

    let theirs = Choices {
        contacts: vec![known.ed25519_pub.clone()],
        ..Choices::default()
    };
    let mut data = archived(&from);
    assert_eq!(into.merge(&mut data, &theirs).unwrap().contacts_replaced, 1);
    assert_eq!(get(&known.ed25519_pub), other);
    assert_eq!(into.merge(&mut data, &theirs).unwrap().contacts_replaced, 0);
}

#[test]
fn that_addresses_were_compared_is_never_taken_without_the_user() {
    let plain = fixtures::contact([1; 32], "Ann");
    let compared = Contact {
        verified_via: Some("in_person".to_string()),
        verified_at: Some(9),
        ..plain.clone()
    };
    for (here, there) in [(&plain, &compared), (&compared, &plain)] {
        let ((_a, from), (_b, into)) = (database(), database());
        contacts::upsert(&into.get().unwrap(), here).unwrap();
        contacts::upsert(&from.get().unwrap(), there).unwrap();
        let mut data = archived(&from);
        let (_, conflicts) = into.compare(&mut data, &Choices::default()).unwrap();
        assert_eq!(conflicts.len(), 1);
        let only = || contacts::list(&into.get().unwrap()).unwrap().remove(0);
        into.merge(&mut data, &Choices::default()).unwrap();
        assert_eq!(only(), *here);
        let theirs = Choices {
            contacts: vec![here.ed25519_pub.clone()],
            ..Choices::default()
        };
        into.merge(&mut data, &theirs).unwrap();
        assert_eq!(only(), *there);
    }
}

#[test]
fn of_two_marks_on_a_message_the_later_one_counts() {
    let ((_a, from), (_b, into)) = (database(), database());
    // Taken back later there, and later here.
    mark(&from, 1, (false, 9), (false, 9));
    mark(&into, 1, (true, 5), (true, 5));
    mark(&from, 2, (true, 5), (true, 5));
    mark(&into, 2, (false, 9), (false, 9));
    // Read there, and removed here.
    mark(&from, 3, (true, 9), (false, 0));
    mark(&into, 3, (false, 0), (true, 5));
    assert_eq!(merged(&from, &into).marks, 2);
    let mut all = [
        (tx(1), false, false),
        (tx(2), false, false),
        (tx(3), true, true),
    ];
    all.sort();
    assert_eq!(marks(&into), all);
    assert!(is_nothing(&merged(&from, &into)));
}

#[test]
fn a_record_in_sent_learns_what_it_did_not_know() {
    let ((_a, from), (_b, into)) = (database(), database());
    let further = SentRow {
        tx_hash: Some(tx(1)),
        confirmed_at: Some(8),
        ..record("one", "confirmed", "a")
    };
    sent::insert(&from.get().unwrap(), &further).unwrap();
    // The other device can say that it has checked it. This one has not.
    assert!(sent::set_compared(&from.get().unwrap(), &further, None, 9).unwrap());
    sent::insert(&into.get().unwrap(), &record("one", "queued", "a")).unwrap();
    // The other way round.
    sent::insert(&from.get().unwrap(), &record("two", "queued", "b")).unwrap();
    sent::insert(&into.get().unwrap(), &record("two", "confirmed", "b")).unwrap();
    let taken = merged(&from, &into);
    assert_eq!((taken.sent, taken.sent_updated), (0, 1));
    let conn = into.get().unwrap();
    let get = |id: &str| sent::get(&conn, id).unwrap().unwrap();
    assert_eq!(get("one"), further);
    assert_eq!(get("two").status, "confirmed");
}

#[test]
fn an_id_can_be_that_of_another_record() {
    let on_testnet = |row: SentRow| SentRow {
        network: DeploymentNetwork::Preprod,
        ..row
    };
    let on = |gateway: &str, row: SentRow| SentRow {
        provider_id: Some(gateway.to_string()),
        ..row
    };
    let here = record("p", "queued", "a");
    let others = [
        record("p", "confirmed", "b"),
        on_testnet(record("p", "confirmed", "a")),
        fixtures::sent("p", "confirmed"),
        on("another", record("p", "confirmed", "a")),
    ];
    for other in others {
        let ((_a, from), (_b, into)) = (database(), database());
        for db in [&from, &into] {
            gateway(db, "g", "https://gateway.example", true);
            gateway(db, "another", "https://another.example", false);
        }
        sent::insert(&into.get().unwrap(), &on("g", here.clone())).unwrap();
        sent::insert(&from.get().unwrap(), &other).unwrap();
        sent::set_merkle_leaves(&from.get().unwrap(), "p", &[tx(3)]).unwrap();
        let taken = merged(&from, &into);
        assert_eq!((taken.sent, taken.sent_updated), (0, 0));
        let conn = into.get().unwrap();
        assert_eq!(
            sent::get(&conn, "p").unwrap().unwrap(),
            on("g", here.clone())
        );
        assert!(sent::merkle_leaves(&conn, "p").unwrap().is_empty());
    }
}

#[test]
fn a_draft_that_was_changed_on_both_devices_is_kept_in_both_versions() {
    let ((_a, from), (_b, into)) = (database(), database());
    let here = fixtures::draft("d");
    let mut there = fixtures::draft("d");
    there.payload.mode = DraftMode::People;
    drafts::upsert(&into.get().unwrap(), &here).unwrap();
    drafts::upsert(&from.get().unwrap(), &there).unwrap();
    assert_eq!(merged(&from, &into).drafts_in_both, 1);
    let mut modes: Vec<_> = drafts::list(&into.get().unwrap())
        .unwrap()
        .into_iter()
        .map(|draft| (draft.id == "d", draft.payload.mode))
        .collect();
    modes.sort_by_key(|(is_the_one, _)| !is_the_one);
    assert_eq!(
        modes,
        [(true, DraftMode::Public), (false, DraftMode::People)]
    );
    assert!(is_nothing(&merged(&from, &into)));
}

#[test]
fn a_file_of_a_draft_comes_as_its_name_and_not_as_a_place_on_this_device() {
    let ((_a, from), (_b, into)) = (database(), database());
    let mut draft = fixtures::draft("d");
    let paths = [
        "/Users/ann/plan.pdf",
        "C:\\Users\\ann\\draft.pdf",
        // Two that only their folders tell apart.
        "/Users/ann/later/plan.pdf",
        "C:\\draft.pdf",
    ];
    draft.payload.files = paths.map(str::to_string).to_vec();
    draft.payload.merkle.files = vec!["/Users/ann/later/plan.pdf".to_string()];
    drafts::upsert(&from.get().unwrap(), &draft).unwrap();
    merged(&from, &into);
    let taken = drafts::list(&into.get().unwrap()).unwrap().remove(0);
    let names = ["plan.pdf", "draft.pdf", "later/plan.pdf", "C/draft.pdf"];
    assert_eq!(taken.payload.files, names);
    assert_eq!(taken.payload.merkle.files, ["later/plan.pdf"]);
    // It is the same draft when it comes again, there and here.
    assert!(is_nothing(&merged(&from, &into)));
    assert!(is_nothing(&merged(&into, &from)));
}

/// The user finds the files of a draft again one by one.
#[test]
fn a_draft_whose_files_are_found_again_in_part_is_the_same_draft() {
    let ((_a, from), (_b, into)) = (database(), database());
    let mut draft = fixtures::draft("d");
    draft.payload.files = ["/there/plan.pdf", "/there/list.pdf"]
        .map(str::to_string)
        .to_vec();
    drafts::upsert(&from.get().unwrap(), &draft).unwrap();
    merged(&from, &into);
    draft.payload.files = ["/here/plan.pdf", "list.pdf"].map(str::to_string).to_vec();
    for path in ["/there/plan.pdf", "/here/plan.pdf"] {
        draft.payload.files[0] = path.to_string();
        drafts::upsert(&into.get().unwrap(), &draft).unwrap();
        let in_both = u32::from(path != "/there/plan.pdf");
        assert_eq!(merged(&from, &into).drafts_in_both, in_both, "{path}");
    }
}

#[test]
fn a_draft_with_another_file_of_the_same_name_is_another_draft() {
    let ((_a, from), (_b, into)) = devices();
    let with = |db: &Database, path: &str| {
        let mut draft = fixtures::draft("d");
        draft.payload.files = vec![path.to_string()];
        drafts::upsert(&db.get().unwrap(), &draft).unwrap();
    };
    with(&from, "/old/report.pdf");
    begin(&from, "one", "a file", Some("d"));
    with(&into, "/new/report.pdf");
    assert_eq!(merged(&from, &into).drafts_in_both, 1);
    finish(&into, "one", "poe");
    // The one that was published went, and the one that is here did not.
    let left = drafts::list(&into.get().unwrap()).unwrap().remove(0);
    assert_eq!(
        (left.id.as_str(), &*left.payload.files),
        ("d", &["/new/report.pdf".to_string()][..])
    );
}

#[test]
fn a_draft_is_that_of_one_publication() {
    let ((_a, here), (_b, there)) = devices();
    for db in [&here, &there] {
        drafts::upsert(&db.get().unwrap(), &fixtures::draft("d")).unwrap();
    }
    begin(&here, "mine", "signed by one", Some("d"));
    begin(&there, "theirs", "signed by another", Some("d"));
    assert_eq!(merged(&there, &here).publications, 1);
    finish(&here, "theirs", "poe");
    assert_eq!(draft_ids(&here), ["d"]);
    let conn = here.get().unwrap();
    let (_, of) = drafts::get_with_publication(&conn, "d").unwrap().unwrap();
    assert_eq!(of.as_deref(), Some("mine"));
}

#[test]
fn what_was_published_on_one_device_is_not_published_again_on_the_other() {
    let ((_a, here), (_b, there)) = devices();
    drafts::upsert(&here.get().unwrap(), &fixtures::draft("d")).unwrap();
    begin(&here, "one", "a file", Some("d"));
    merged(&here, &there);
    assert_eq!(under_way(&there), [("one".to_string(), Wish::Unknown)]);
    // An archive from before the end says nothing about it.
    let mut before = archived(&here);
    finish(&here, "one", "poe");
    let taken = here.merge(&mut before, &Choices::default()).unwrap();
    assert!(is_nothing(&taken));
    assert!(under_way(&here).is_empty() && draft_ids(&here).is_empty());
    // One from after it ends the publication there.
    let taken = merged(&here, &there);
    assert_eq!((taken.sent, taken.publications_ended), (1, 1));
    assert!(under_way(&there).is_empty() && draft_ids(&there).is_empty());
}

#[test]
fn a_record_ends_only_the_part_that_publishes_the_same() {
    let ((_a, here), (_b, there)) = devices();
    begin(&here, "one", "a file", None);
    begin(&there, "one", "another file", None);
    finish(&there, "one", "poe");
    let taken = merged(&there, &here);
    assert_eq!((taken.sent, taken.publications_ended), (1, 0));
    assert_eq!(under_way(&here), [("one".to_string(), Wish::Publish)]);
}

#[test]
fn a_record_of_the_other_device_does_not_keep_out_the_one_that_was_sent_from_here() {
    let ((_a, here), (_b, there)) = devices();
    begin(&here, "one", "a file", None);
    merged(&here, &there);
    // Each device has sealed the file, and sent its own record. Only that one has its answer.
    let conn = here.get().unwrap();
    publications::set_record(&conn, "one", 0, b"the record", "another digest").unwrap();
    publications::set_may_be_published(&conn, "one", 0, true).unwrap();
    finish(&there, "one", "theirs");
    let taken = merged(&there, &here);
    assert_eq!((taken.sent, taken.publications_ended), (1, 0));

    sent::insert(&conn, &record("mine", "submitting", "another digest")).unwrap();
    publications::end_part(&conn, "one", 0, "mine").unwrap();
    assert!(under_way(&here).is_empty());
    let mine: Vec<_> = sent::of_publication(&conn, "one").unwrap();
    assert_eq!(mine.len(), 1);
    assert_eq!(mine[0].poe_id, "mine");
    assert_eq!(sent::list_all(&conn).unwrap().len(), 2);
}

/// `a file` is published as `poe_id` at the moment `at`.
fn publish_at(db: &Database, id: &str, poe_id: &str, at: i64) {
    begin(db, id, "a file", None);
    let conn = db.get().unwrap();
    let row = SentRow {
        created_at: at,
        ..record(poe_id, "confirmed", "a")
    };
    sent::insert(&conn, &row).unwrap();
    publications::end_part(&conn, id, 0, poe_id).unwrap();
}

#[test]
fn a_part_that_was_published_here_since_is_done_in_the_publication_that_comes_in() {
    let ((_a, here), (_b, there)) = devices();
    begin_all(&there, "theirs", &["a file", "another file"], None);
    publish_at(&here, "mine", "poe", 2);
    assert_eq!(merged(&there, &here).publications, 1);
    let conn = here.get().unwrap();
    let parts = publications::parts(&conn, "theirs").unwrap();
    let done: Vec<_> = parts.iter().map(|part| part.poe_id.as_deref()).collect();
    assert_eq!(done, [Some("poe"), None]);
    // It is among the records of both.
    for id in ["mine", "theirs"] {
        let records = sent::of_publication(&conn, id).unwrap();
        assert_eq!(records.len(), 1, "{id}");
    }
    assert!(is_nothing(&merged(&there, &here)));
}

#[test]
fn what_was_published_here_since_does_not_come_in_to_be_published_again() {
    // Begun there at 1. What was published before that, the user knew of.
    for (published_at, comes) in [(0, 1), (2, 0)] {
        let ((_a, here), (_b, there)) = devices();
        begin(&there, "theirs", "a file", None);
        publish_at(&here, "mine", "poe", published_at);
        assert_eq!(merged(&there, &here).publications, comes, "{published_at}");
        assert_eq!(under_way(&here).len(), comes as usize);
    }
}

/// Nobody else would hear that the record was taken there, and paid for.
#[test]
fn what_may_have_been_sent_from_there_comes_in_to_be_asked_about() {
    let ((_a, here), (_b, there)) = devices();
    begin(&there, "theirs", "a file", None);
    let sent_there = "UPDATE publish_part SET may_be_published = 1";
    there.get().unwrap().execute(sent_there, []).unwrap();
    publish_at(&here, "mine", "poe", 2);
    assert_eq!(merged(&there, &here).publications, 1);
    let conn = here.get().unwrap();
    let part = publications::parts(&conn, "theirs").unwrap().remove(0);
    assert!(part.may_be_published && part.poe_id.is_none());
}

/// A gateway may call a record failed that is on the chain all the same.
#[test]
fn a_failed_record_may_be_published_until_the_chain_was_asked() {
    let (_a, db) = devices().0;
    publish_at(&db, "mine", "poe", 2);
    let conn = db.get().unwrap();
    let set = |what: &str| {
        conn.execute(&format!("UPDATE sent SET {what} WHERE poe_id = 'poe'"), [])
            .unwrap();
    };
    let before = || {
        let whats = ["another file", "a file"].into_iter();
        let last = publications::published_before(&conn, whats).unwrap();
        last.map(|last| (last.id, last.how))
    };
    let mine = |how| Some(("poe".to_string(), how));
    assert_eq!(before(), mine(HowPublished::Published));
    set("status = 'failed', tx_hash = NULL");
    assert_eq!(before(), None);
    set("tx_hash = 'ab'");
    assert_eq!(before(), mine(HowPublished::Failed));
    set("chain_verified = 0");
    assert_eq!(before(), None);
    set("chain_verified = 1");
    assert_eq!(before(), mine(HowPublished::Published));

    // What is certain is told, also when it was earlier: of another part, and of the same.
    set("chain_verified = NULL");
    begin(&db, "earlier", "another file", None);
    let earlier = SentRow {
        created_at: 1,
        ..record("earlier", "confirmed", "b")
    };
    sent::insert(&conn, &earlier).unwrap();
    publications::end_part(&conn, "earlier", 0, "earlier").unwrap();
    let certain = Some(("earlier".to_string(), HowPublished::Published));
    assert_eq!(before(), certain);
    conn.execute("UPDATE sent_part SET what = 'a file'", [])
        .unwrap();
    assert_eq!(before(), certain);
}

/// The only part of the publication `one` and its only file.
fn of_one(db: &Database) -> (publications::Part, publications::PartFile) {
    let conn = db.get().unwrap();
    let part = publications::parts(&conn, "one").unwrap().remove(0);
    (
        part,
        publications::files(&conn, "one", 0).unwrap().remove(0),
    )
}

#[test]
fn what_was_paid_for_on_one_device_is_not_paid_for_again_on_the_other() {
    let ((_a, here), (_b, there)) = devices();
    begin(&here, "one", "a file", None);
    merged(&here, &there);
    let stored = |db: &Database, uri: &str| {
        publications::set_stored(&db.get().unwrap(), "one", 0, 0, uri, Some(5)).unwrap();
    };
    stored(&here, "ar://here");
    // Not of another account, and not while its job is at it.
    let set_account = |account: &str| {
        let conn = there.get().unwrap();
        conn.execute(
            "UPDATE publication SET provider_fingerprint = ?1",
            [account],
        )
        .unwrap();
    };
    set_account("another");
    assert_eq!(merged(&here, &there).publications_updated, 0);
    set_account("account of g");
    let running = Choices {
        running: ["one".to_string()].into(),
        ..Choices::default()
    };
    let taken = there.merge(&mut archived(&here), &running).unwrap();
    assert_eq!(
        (taken.publications_updated, of_one(&there).1.uri),
        (0, None)
    );

    assert_eq!(merged(&here, &there).publications_updated, 1);
    assert_eq!(of_one(&there), of_one(&here));
    assert_eq!(under_way(&there), [("one".to_string(), Wish::Unknown)]);
    assert!(is_nothing(&merged(&here, &there)));

    // The record too, for a second one would be paid for again.
    publications::set_record(&here.get().unwrap(), "one", 0, b"the record", "its digest").unwrap();
    assert_eq!(merged(&here, &there).publications_updated, 1);
    assert_eq!(of_one(&there), of_one(&here));
    // What is behind says nothing.
    assert!(is_nothing(&merged(&there, &here)));
}

#[test]
fn what_was_paid_for_here_is_kept_when_the_other_device_paid_too() {
    let ((_a, here), (_b, there)) = devices();
    begin(&here, "one", "a file", None);
    merged(&here, &there);
    for (db, uri) in [(&here, "ar://here"), (&there, "ar://there")] {
        publications::set_stored(&db.get().unwrap(), "one", 0, 0, uri, Some(5)).unwrap();
    }
    publications::set_record(&there.get().unwrap(), "one", 0, b"a record", "its digest").unwrap();
    assert!(is_nothing(&merged(&there, &here)));
    assert_eq!(of_one(&here).1.uri.as_deref(), Some("ar://here"));
}

#[test]
fn a_publication_that_runs_here_is_left_to_its_job() {
    let ((_a, here), (_b, there)) = devices();
    begin(&here, "one", "a file", None);
    merged(&here, &there);
    finish(&here, "one", "poe");
    let running = Choices {
        running: ["one".to_string()].into(),
        ..Choices::default()
    };
    there.merge(&mut archived(&here), &running).unwrap();
    assert_eq!(under_way(&there), [("one".to_string(), Wish::Unknown)]);
    // Its record is there, and the job can still say that it is.
    publications::end_part(&there.get().unwrap(), "one", 0, "poe").unwrap();
    assert!(under_way(&there).is_empty());
}

#[test]
fn the_same_is_not_under_way_twice() {
    let ((_a, here), (_b, there)) = devices();
    begin(&here, "mine", "a file", None);
    begin(&there, "theirs", "a file", None);
    begin(&there, "another", "another file", None);
    assert_eq!(merged(&there, &here).publications, 1);
    let ids: Vec<_> = under_way(&here).into_iter().map(|(id, _)| id).collect();
    assert_eq!(ids.len(), 2);
    assert!(ids.contains(&"mine".to_string()) && ids.contains(&"another".to_string()));
}

/// The rest of the publication does not get lost with it.
#[test]
fn only_what_is_under_way_here_is_left_out_of_a_publication() {
    let ((_a, here), (_b, there)) = devices();
    begin(&here, "mine", "a file", None);
    begin_all(&there, "theirs", &["a file", "another file"], None);
    let positions = |db: &Database| -> Vec<u32> {
        let parts = publications::parts(&db.get().unwrap(), "theirs").unwrap();
        parts.into_iter().map(|part| part.position).collect()
    };
    assert_eq!(merged(&there, &here).publications, 1);
    assert_eq!(positions(&here), [1]);
    assert!(is_nothing(&merged(&there, &here)));

    // One that was sent from there is asked about, for it may be published and paid for.
    let (_c, third) = devices().1;
    begin(&third, "mine", "a file", None);
    let conn = there.get().unwrap();
    publications::set_record(&conn, "theirs", 0, b"the record", "its digest").unwrap();
    publications::set_may_be_published(&conn, "theirs", 0, true).unwrap();
    assert_eq!(merged(&there, &third).publications, 1);
    assert_eq!(positions(&third), [0, 1]);
}

#[test]
fn a_publication_comes_in_without_the_places_of_its_files() {
    let ((_a, here), (_b, there)) = devices();
    let part = publications::NewPart {
        plan_json: r#"{"files":[{"path":"/there/plan.pdf","size":1},{"path":"C:\\there\\list.pdf","size":2}]}"#
            .to_string(),
        ..fixtures::part(2)
    };
    let publication = fixtures::publication("one", "g");
    let mut conn = there.get().unwrap();
    publications::insert(&mut conn, &publication, &[part], None).unwrap();
    merged(&there, &here);
    let plan: serde_json::Value = serde_json::from_str(&of_one(&here).0.plan_json).unwrap();
    let files = serde_json::json!([
        { "path": "plan.pdf", "size": 1 },
        { "path": "list.pdf", "size": 2 },
    ]);
    assert_eq!(plan["files"], files);
}

#[test]
fn a_gateway_is_known_by_its_address_and_its_account() {
    type Gateway<'a> = (&'a str, &'a str, Option<&'a str>);
    let with = |gateways: &[Gateway<'_>]| {
        let (dir, db) = database();
        for (n, (id, address, account)) in gateways.iter().enumerate() {
            gateway_with(&db, id, address, *account, n == 0);
        }
        (dir, db)
    };
    let (one, two) = ("https://one.example", "https://two.example");
    let theirs = |account| ("theirs", one, account);
    let mine = |account| ("mine", one, account);
    let cases: [(&[Gateway<'_>], &[Gateway<'_>], Option<&str>); 9] = [
        // The same account, or the only one there is when a side does not say.
        (&[mine(Some("a"))], &[theirs(Some("a"))], Some("mine")),
        (&[mine(Some("a"))], &[theirs(None)], Some("mine")),
        (&[mine(None)], &[theirs(Some("a"))], Some("mine")),
        // Another account, another address, or nobody can tell.
        (&[mine(Some("b"))], &[theirs(Some("a"))], None),
        (&[("mine", two, Some("a"))], &[theirs(Some("a"))], None),
        (
            &[mine(None), ("other", one, None)],
            &[theirs(Some("a"))],
            None,
        ),
        (&[mine(None)], &[theirs(None), ("other", one, None)], None),
        // One that came earlier, whose key was changed here since, and one that has it now.
        (&[theirs(Some("b"))], &[theirs(Some("a"))], Some("theirs")),
        (
            &[theirs(Some("b")), mine(Some("a"))],
            &[theirs(Some("a"))],
            Some("mine"),
        ),
    ];
    for (n, (here, there, expected)) in cases.into_iter().enumerate() {
        let ((_a, into), (_b, from)) = (with(here), with(there));
        begin_on(&from, "p", "theirs");
        let take = || {
            let mut gateways = merged(&from, &into).gateways.into_iter();
            gateways.find(|one| one.archived_id == "theirs").unwrap()
        };
        let taken = take();
        assert_eq!(taken.is_new, expected.is_none(), "{n}");
        assert_eq!(taken.id, expected.unwrap_or("theirs"), "{n}");
        let conn = into.get().unwrap();
        let publication = publications::get(&conn, "p").unwrap().unwrap();
        assert_eq!(publication.provider_id, taken.id, "{n}");
        // The one that was in use here still is.
        assert_eq!(
            providers::active(&conn).unwrap().unwrap().id,
            here[0].0,
            "{n}"
        );
        // The second time it is the same one.
        let again = take();
        assert_eq!((again.id, again.is_new), (taken.id, false), "{n}");
    }
}

#[test]
fn two_accounts_of_an_archive_are_not_one_here() {
    let one = "https://one.example";
    let ((_a, into), (_b, from)) = (database(), database());
    // It had the first account when the archive was made, and has the second one since.
    gateway_with(&into, "g", one, Some("b"), true);
    gateway_with(&from, "g", one, Some("a"), true);
    gateway_with(&from, "h", one, Some("b"), false);
    begin_on(&from, "p", "g");
    let taken = merged(&from, &into).gateways;
    let of = |id: &str| taken.iter().find(|one| one.archived_id == id).unwrap();
    assert!(of("g").is_new && of("g").id != "g");
    assert_eq!((of("h").is_new, &*of("h").id), (false, "g"));
    let conn = into.get().unwrap();
    let publication = publications::get(&conn, "p").unwrap().unwrap();
    assert_eq!(publication.provider_id, of("g").id);
    assert!(is_nothing(&merged(&from, &into)));
}

#[test]
fn a_gateway_that_was_moved_here_is_not_taken_for_the_one_it_was() {
    let ((_a, into), (_b, from)) = (database(), database());
    gateway(&into, "g", "https://moved.example", true);
    gateway(&from, "g", "https://gateway.example", true);
    begin_on(&from, "p", "g");
    let taken = merged(&from, &into).gateways.remove(0);
    assert!(taken.is_new && taken.id != "g");
    let conn = into.get().unwrap();
    let publication = publications::get(&conn, "p").unwrap().unwrap();
    assert_eq!(publication.provider_id, taken.id);
    assert_eq!(providers::list(&conn).unwrap().len(), 2);
    assert!(is_nothing(&merged(&from, &into)));
}

/// The first one has the id here that the second one has in the archive.
#[test]
fn two_gateways_of_an_archive_never_get_one_id() {
    let one = "https://one.example";
    let ((_a, into), (_b, from)) = (database(), database());
    gateway(&into, "g", "https://moved.example", true);
    gateway_with(&from, "g", one, Some("a"), true);
    let taken = merged(&from, &into).gateways.remove(0).id;
    let ((_c, into), _) = (database(), ());
    gateway(&into, "g", "https://moved.example", true);
    gateway_with(&from, &taken, one, Some("b"), false);

    let gateways = merged(&from, &into).gateways;
    assert!(gateways.iter().all(|gateway| gateway.is_new));
    assert_ne!(gateways[0].id, gateways[1].id);
    assert_eq!(providers::list(&into.get().unwrap()).unwrap().len(), 3);
    assert!(is_nothing(&merged(&from, &into)));
}

fn begin_on(db: &Database, id: &str, gateway: &str) {
    let publication = fixtures::publication(id, gateway);
    let begun = publications::insert(
        &mut db.get().unwrap(),
        &publication,
        &[fixtures::part(0)],
        None,
    );
    assert_eq!(begun.unwrap(), publications::Inserted::Yes);
}

#[test]
fn only_a_whole_copy_of_the_users_data_is_read() {
    let read = |bytes: &[u8]| ArchivedData::read(bytes, bytes.len());
    let changed = |sql: &str| {
        let (_dir, db) = database();
        contacts::upsert(&db.get().unwrap(), &fixtures::contact([1; 32], "Ann")).unwrap();
        let mut data = db.archive().unwrap();
        data.0.execute_batch(sql).unwrap();
        let bytes = data.bytes().unwrap().to_vec();
        bytes
    };
    let whole = changed("");
    assert!(read(&whole).is_ok());
    let refused = [
        Vec::new(),
        b"no database".to_vec(),
        whole[..whole.len() / 2].to_vec(),
        changed("DROP TABLE contact"),
        changed("ALTER TABLE contact DROP COLUMN notes"),
        changed("ALTER TABLE contact ADD COLUMN more TEXT"),
        changed(
            "DROP TABLE blocked_sender; CREATE TABLE blocked_sender \
               (blocked_at INTEGER NOT NULL, ed25519_pub TEXT PRIMARY KEY) STRICT",
        ),
        changed("CREATE TABLE more (a)"),
        changed("CREATE VIEW more AS SELECT 1"),
        changed("CREATE TRIGGER more AFTER INSERT ON contact BEGIN DELETE FROM contact; END"),
        changed(
            "PRAGMA foreign_keys = OFF; \
             INSERT INTO sent_part VALUES ('p', 0, 'w', 'not there')",
        ),
        changed("PRAGMA user_version = 0"),
    ];
    for (n, bytes) in refused.iter().enumerate() {
        assert!(matches!(read(bytes), Err(OpenError::Damaged(_))), "{n}");
    }
    let newer = changed("PRAGMA user_version = 1000");
    assert!(matches!(read(&newer), Err(OpenError::Newer { .. })));
    // As many bytes as it is said to have, and no fewer.
    assert!(ArchivedData::read(&whole[..], whole.len() + 1).is_err());
}
