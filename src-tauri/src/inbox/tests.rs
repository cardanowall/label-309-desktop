//! Trying the sealed records with the user's identities: one batch, a whole pass,
//! and what is said about new messages. The records are really sealed, and the
//! databases are real.

use std::collections::HashMap;

use cardanowall::sealed_poe::SealedKem;
use tauri::Manager;
use tempfile::TempDir;

use crate::db::inbox::{InboxFilter, InboxMessage};
use crate::db::scans::{self, IdentityScan};
use crate::db::{inbox as db_inbox, records, Database};
use crate::fixtures::{block_time, key_of, shown, signer, take, tx, Fixture, GATEWAY};
use crate::inbox::InboxArrival;
use crate::ipc::error::IpcErrorCode;
use crate::notify::{of_messages, Subject};
use crate::secret::SecretInput;
use crate::settings::{LocalePreference, NotificationTier};
use crate::state::AppState;
use crate::vault::protection::UnlockMode;

use super::scan::{run_pass, scan_batch, BatchOutcome, PassEnd, PassOutcome};
use super::{CRYPTO_PROFILE, INBOX_SCAN_BATCH, NOTIFY_RECENCY_WINDOW_SECS};

/// Seeds of two identities of the user and of a stranger.
const ME: [u8; 32] = [1; 32];
const WORK: [u8; 32] = [2; 32];
const STRANGER: [u8; 32] = [9; 32];

/// A mock-runtime app managing a real `AppState` over a fresh temp dir, with the
/// temp dir kept alive for the test's duration.
struct TestApp {
    app: tauri::App<tauri::test::MockRuntime>,
    _dir: TempDir,
}

impl TestApp {
    /// The gateway whose records come in is the one that is shown.
    fn new() -> Self {
        let (dir, state) = crate::state::testing::app_state();
        let gateway = crate::db::models::Provider {
            base_url: GATEWAY.to_string(),
            ..crate::fixtures::provider("g", true)
        };
        crate::db::providers::insert(&state.db().get().unwrap(), &gateway).unwrap();
        let app = crate::state::testing::app_with(state);
        Self { app, _dir: dir }
    }

    /// The app with an unlocked vault that holds the identity [`ME`].
    fn with_me() -> (Self, String) {
        let t = Self::new();
        t.create_vault();
        let me = t.import_identity(ME, "Me");
        (t, me)
    }

    fn state(&self) -> tauri::State<'_, AppState> {
        self.app.state::<AppState>()
    }

    fn create_vault(&self) {
        let pw = SecretInput::new("correct horse battery staple".to_string());
        let session = self
            .state()
            .vault()
            .create(UnlockMode::Passphrase, Some(&pw))
            .expect("create vault");
        let gen = self.state().unlock_generation();
        let (_, installed) = self.state().try_install_session(session, gen);
        assert!(installed, "the create session must install");
    }

    /// Import an identity from its seed. Returns its id.
    fn import_identity(&self, seed: [u8; 32], label: &str) -> String {
        let seed_hex = SecretInput::new(cardanowall::hex::encode(&seed));
        self.state()
            .change_vault(|vault, session| {
                vault.import_identity(session, label.to_string(), &seed_hex)
            })
            .expect("import identity")
            .identity_id
    }

    fn db(&self) -> Database {
        self.state().db().clone()
    }

    /// Take in the record `n`, which is in the block at height `n`.
    fn receive(&self, n: u32, record: &Fixture) {
        take(&self.db(), &[record.row(&tx(n), n.into())]);
    }

    /// The same with a record sealed to `recipients`.
    fn receive_sealed(&self, n: u32, recipients: &[[u8; 32]]) {
        self.receive(n, &Fixture::sealed(&n.to_be_bytes(), recipients));
    }

    /// Take in a record sealed to [`ME`] from a block made `ago` seconds before now.
    fn receive_from_a_block_made(&self, n: u32, ago: i64) {
        let height =
            (crate::db::now_secs() - ago - block_time(0)) / (block_time(1) - block_time(0));
        let record = Fixture::sealed(&n.to_be_bytes(), &[ME]);
        take(
            &self.db(),
            &[record.row(&tx(n), u64::try_from(height).unwrap())],
        );
    }

    /// A pass without a limit.
    fn pass(&self) -> PassOutcome {
        self.pass_within(u64::MAX)
    }

    fn pass_within(&self, slot_budget: u64) -> PassOutcome {
        run_pass(&self.state(), slot_budget, &|| true)
    }

    fn messages(&self, identity_id: Option<&str>) -> Vec<InboxMessage> {
        let filter = InboxFilter {
            identity_id,
            ..InboxFilter::default()
        };
        let conn = self.db().get().unwrap();
        db_inbox::page(&conn, shown(&conn), filter, None, -1).unwrap()
    }

    /// The hashes of the messages for `identity_id`, the newest first.
    fn hashes(&self, identity_id: &str) -> Vec<String> {
        self.messages(Some(identity_id))
            .into_iter()
            .map(|message| message.record.tx_hash)
            .collect()
    }

    fn seq(&self, n: u32) -> i64 {
        let conn = self.db().get().unwrap();
        records::get(&conn, shown(&conn), &tx(n))
            .unwrap()
            .unwrap()
            .mirror_seq
    }

    fn progress(&self, identity_id: &str) -> IdentityScan {
        scans::get(&self.db().get().unwrap(), identity_id).unwrap()
    }

    /// Move an identity to `to`, wherever it is.
    fn put_at(&self, identity_id: &str, to: IdentityScan) {
        let from = self.progress(identity_id);
        let moved = self
            .db()
            .with_tx(|tx| scans::advance(tx, identity_id, from, to));
        assert!(moved.unwrap());
    }

    /// Try all sealed records in one batch, with `watermark` for every identity.
    fn batch(&self, watermark: i64, slot_budget: u64, go_on: &dyn Fn() -> bool) -> BatchOutcome {
        let conn = self.db().get().unwrap();
        let records = records::list_sealed_for_scan(&conn, 0, i64::MAX, 100).unwrap();
        self.state()
            .with_recipient_keys(|_, keys| {
                let progress: HashMap<_, _> = keys
                    .iter()
                    .map(|key| {
                        let scan = IdentityScan {
                            watermark,
                            ..IdentityScan::default()
                        };
                        (key.identity_id().to_string(), scan)
                    })
                    .collect();
                scan_batch(&records, keys, &progress, slot_budget, go_on)
            })
            .expect("unlocked")
    }
}

// --- a pass ----------------------------------------------------------------

#[test]
fn an_imported_identity_finds_its_old_messages_among_the_records_here() {
    let t = TestApp::new();
    t.create_vault();
    t.receive_sealed(1, &[ME]);
    (2..12).for_each(|n| t.receive_sealed(n, &[STRANGER]));
    t.receive(12, &Fixture::open(b"public"));

    let me = t.import_identity(ME, "Me");
    let outcome = t.pass();
    assert!(matches!(outcome.end, PassEnd::Done));
    assert_eq!((outcome.matched, outcome.scanned), (1, 11));
    assert_eq!(t.hashes(&me), [tx(1)]);
    // The public record at the end is behind it as well.
    let progress = t.progress(&me);
    assert_eq!(progress.watermark, t.seq(12));
    assert!(progress.backfilled);
}

#[test]
fn a_pass_tries_only_what_an_identity_has_not_tried() {
    let (t, me) = TestApp::with_me();
    t.receive_sealed(1, &[ME, WORK]);
    assert_eq!(t.pass().scanned, 1);
    assert_eq!(t.pass().scanned, 0);

    // An older block that arrives later is news to it all the same.
    t.receive_sealed(5, &[ME]);
    t.pass();
    t.receive_sealed(3, &[ME]);
    assert_eq!(t.pass().scanned, 1);
    assert_eq!(t.hashes(&me), [5, 3, 1].map(tx));

    // Another identity starts from the beginning, and the first one stays.
    let work = t.import_identity(WORK, "Work");
    let outcome = t.pass();
    assert_eq!((outcome.scanned, outcome.matched), (3, 1));
    assert_eq!(t.hashes(&work), [tx(1)]);
    assert_eq!(t.messages(None)[2].recipients.len(), 2);
}

#[test]
fn an_empty_database_is_caught_up_with_at_once() {
    let (t, me) = TestApp::with_me();
    assert!(matches!(t.pass().end, PassEnd::Done));
    assert!(t.progress(&me).backfilled);
}

#[test]
fn every_kind_of_key_and_every_item_is_tried() {
    let (t, me) = TestApp::with_me();
    let work = t.import_identity(WORK, "Work");
    t.receive(
        1,
        &Fixture::sealed_with(b"a", SealedKem::Mlkem768X25519, &[ME]),
    );
    // Items that cannot be opened stand before and between those that can.
    t.receive(
        2,
        &Fixture::open(b"public")
            .and(Fixture::sealed_with_an_unknown_kem(b"later"))
            .and(Fixture::sealed(b"b", &[WORK]))
            .and(Fixture::sealed(b"c", &[STRANGER]))
            .and(Fixture::sealed(b"d", &[STRANGER, ME])),
    );
    t.pass();
    assert_eq!(t.hashes(&me), [2, 1].map(tx));
    let both = &t.messages(None)[0].recipients;
    let found: Vec<_> = both
        .iter()
        .map(|r| (r.item_idx, r.identity_id.as_str()))
        .collect();
    assert_eq!(found, [(2, work.as_str()), (4, me.as_str())]);
}

#[test]
fn a_pass_over_many_batches_misses_none_between_them() {
    let (t, me) = TestApp::with_me();
    let count = INBOX_SCAN_BATCH as u32 * 2 + 3;
    let rows: Vec<_> = (0..count)
        .map(|n| {
            let to = if n % 7 == 0 { WORK } else { STRANGER };
            let record = Fixture::sealed(&n.to_be_bytes(), &[ME, to]);
            record.row(&tx(n), n.into())
        })
        .collect();
    take(&t.db(), &rows[..100]);
    t.pass();
    // Now one is ahead of the other.
    let work = t.import_identity(WORK, "Work");
    take(&t.db(), &rows[100..]);
    assert_eq!(t.pass().scanned, count);
    assert_eq!(t.hashes(&me).len(), count as usize);
    assert_eq!(t.hashes(&work).len(), count.div_ceil(7) as usize);
}

#[test]
fn a_stored_record_that_no_longer_reads_does_not_end_the_pass() {
    let (t, me) = TestApp::with_me();
    t.receive_sealed(1, &[ME]);
    t.receive_sealed(2, &[ME]);
    t.db()
        .get()
        .unwrap()
        .execute(
            "UPDATE record_body SET metadata_cbor = x'ff' WHERE mirror_seq = ?1",
            [t.seq(1)],
        )
        .unwrap();
    let outcome = t.pass();
    assert_eq!((outcome.scanned, outcome.dropped), (2, 1));
    assert_eq!(t.hashes(&me), [tx(2)]);
    assert_eq!(t.progress(&me).watermark, t.seq(2));
}

#[test]
fn a_build_with_more_algorithms_tries_everything_again() {
    let (t, me) = TestApp::with_me();
    t.receive_sealed(1, &[ME]);
    let conn = t.db().get().unwrap();
    let older = IdentityScan {
        watermark: t.seq(1),
        backfilled: true,
        crypto_profile: CRYPTO_PROFILE - 1,
    };
    t.put_at(&me, older);
    assert_eq!(t.pass().matched, 1);
    let progress = t.progress(&me);
    assert_eq!(progress.crypto_profile, CRYPTO_PROFILE);
    // And once more changes nothing the user did.
    db_inbox::mark_read(
        &conn,
        shown(&conn),
        &key_of(&conn, shown(&conn), &tx(1)),
        true,
    )
    .unwrap();
    t.put_at(&me, older);
    t.pass();
    let messages = t.messages(Some(&me));
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0].recipients.len(), 1);
    assert!(messages[0].read);
}

#[test]
fn a_locked_vault_ends_the_pass() {
    let (t, me) = TestApp::with_me();
    t.receive_sealed(1, &[ME]);
    t.state().lock_session();
    let outcome = t.pass();
    let PassEnd::Failed(err) = outcome.end else {
        panic!("{outcome:?}");
    };
    assert_eq!(err.code, IpcErrorCode::Locked);
    assert_eq!(t.progress(&me), IdentityScan::default());
}

#[test]
fn a_pass_that_is_stopped_keeps_what_it_did_and_goes_on_later() {
    let (t, me) = TestApp::with_me();
    (1..=5).for_each(|n| t.receive_sealed(n, &[ME]));
    // One question before the batch and one before each record.
    let questions = std::cell::Cell::new(0);
    let outcome = run_pass(&t.state(), u64::MAX, &|| {
        questions.set(questions.get() + 1);
        questions.get() <= 4
    });
    assert!(matches!(outcome.end, PassEnd::Stopped));
    assert_eq!(outcome.scanned, 3);
    assert_eq!(t.progress(&me).watermark, t.seq(3));
    assert!(!t.progress(&me).backfilled);
    assert_eq!(t.pass().scanned, 2);
    assert_eq!(t.hashes(&me).len(), 5);
}

#[test]
fn a_pass_stores_nothing_for_an_identity_that_was_removed_meanwhile() {
    let (t, me) = TestApp::with_me();
    let work = t.import_identity(WORK, "Work");
    t.receive_sealed(1, &[ME, WORK]);
    let left: Vec<_> = {
        let state = t.state();
        let all = state.identity_projections().expect("projections");
        all.into_iter().filter(|p| p.identity_id == me).collect()
    };
    let outcome = run_pass(&t.state(), u64::MAX, &|| {
        crate::db::identities::reconcile(&t.db().get().unwrap(), &left).unwrap();
        true
    });
    assert!(matches!(outcome.end, PassEnd::Overtaken), "{outcome:?}");
    assert_eq!(outcome.matched, 0);
    let orphans: i64 = t
        .db()
        .get()
        .unwrap()
        .query_row(
            "SELECT (SELECT COUNT(*) FROM inbox_match WHERE identity_id = ?1) \
                  + (SELECT COUNT(*) FROM identity_scan WHERE identity_id = ?1)",
            [&work],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(orphans, 0);
}

/// An older copy of the vault may have the same seed under an id of its own, and go again.
#[test]
fn what_is_known_of_a_seed_stays_with_it_under_another_id() {
    use crate::db::{identities, sent};
    let (t, me) = TestApp::with_me();
    t.receive_sealed(1, &[ME]);
    t.pass();
    let conn = t.db().get().unwrap();
    let mine = crate::db::models::SentRow {
        identity_id: Some(me.clone()),
        ..crate::fixtures::sent("mine", "submitted")
    };
    sent::insert(&conn, &mine).unwrap();
    let known = |id: &str| {
        let sent = sent::get(&conn, "mine").unwrap().unwrap();
        let is_sender = sent.identity_id.as_deref() == Some(id);
        (is_sender, t.hashes(id).len(), t.progress(id))
    };
    let before = known(&me);
    assert!(before.0 && before.1 == 1 && before.2.backfilled);

    let as_it_was = t.state().identity_projections().unwrap();
    let mut other = as_it_was.clone();
    other[0].identity_id = "other".to_string();
    for (projections, id) in [(&other, "other"), (&as_it_was, &me)] {
        identities::add(&conn, projections).unwrap();
        assert_eq!(known(id), before);
    }
    for (projections, id) in [(&other, "other"), (&as_it_was, &me)] {
        identities::reconcile(&conn, projections).unwrap();
        assert_eq!(known(id), before);
    }
    assert_eq!(identities::list(&conn).unwrap().len(), 1);
}

#[test]
fn of_two_passes_from_one_place_the_later_one_gives_way() {
    let (t, me) = TestApp::with_me();
    t.receive_sealed(1, &[ME]);
    let other_ran = std::cell::Cell::new(false);
    let outcome = run_pass(&t.state(), u64::MAX, &|| {
        if !other_ran.replace(true) {
            assert_eq!(t.pass().matched, 1);
        }
        true
    });
    assert!(matches!(outcome.end, PassEnd::Overtaken), "{outcome:?}");
    assert_eq!(outcome.matched, 0);
    assert_eq!(t.progress(&me).watermark, t.seq(1));
    assert_eq!(t.hashes(&me), [tx(1)]);
}

#[test]
fn a_record_that_costs_more_than_the_budget_is_still_passed() {
    let (t, me) = TestApp::with_me();
    t.receive_sealed(1, &[STRANGER, STRANGER, ME]);
    t.receive_sealed(2, &[ME]);
    let first = t.pass_within(2);
    assert!(matches!(first.end, PassEnd::OutOfBudget));
    assert_eq!(first.scanned, 1);
    assert_eq!(t.progress(&me).watermark, t.seq(1));
    assert!(!t.progress(&me).backfilled);

    let second = t.pass_within(2);
    assert!(matches!(second.end, PassEnd::Done));
    assert_eq!(second.scanned, 1);
    assert_eq!(t.hashes(&me), [2, 1].map(tx));
}

#[test]
fn a_pass_with_nothing_to_do_writes_nothing() {
    let (t, _me) = TestApp::with_me();
    t.receive_sealed(1, &[ME]);
    t.pass();
    let conn = t.db().get().unwrap();
    let version = || -> i64 {
        conn.pragma_query_value(Some("records"), "data_version", |row| row.get(0))
            .unwrap()
    };
    let before = version();
    t.pass();
    assert_eq!(version(), before);
}

// --- a batch ---------------------------------------------------------------

#[test]
fn a_batch_leaves_out_an_identity_that_has_tried_the_record() {
    let (t, me) = TestApp::with_me();
    t.receive_sealed(1, &[ME]);
    let seq = t.seq(1);
    let tried = t.batch(seq, u64::MAX, &|| true);
    assert_eq!((tried.matches.len(), tried.slots_attempted), (0, 0));
    let found = t.batch(seq - 1, u64::MAX, &|| true).matches;
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].identity_id, me);
    assert_eq!(found[0].mirror_seq, seq);
}

#[test]
fn an_identity_that_came_after_the_pass_began_waits_for_the_next_one() {
    let (t, me) = TestApp::with_me();
    t.receive_sealed(1, &[ME, WORK]);
    let work = t.import_identity(WORK, "Work");
    let records = records::list_sealed_for_scan(&t.db().get().unwrap(), 0, i64::MAX, 100).unwrap();
    let began_with = HashMap::from([(me.clone(), IdentityScan::default())]);
    let found = t
        .state()
        .with_recipient_keys(|_, keys| {
            scan_batch(&records, keys, &began_with, u64::MAX, &|| true).matches
        })
        .unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].identity_id, me);
    assert_ne!(found[0].identity_id, work);
}

#[test]
fn a_batch_stops_between_records_when_told_or_out_of_budget() {
    let (t, _me) = TestApp::with_me();
    (1..=3).for_each(|n| t.receive_sealed(n, &[ME]));
    let told = t.batch(0, u64::MAX, &|| false);
    assert!(told.stopped && !told.budget_exhausted);
    assert_eq!(told.processed, 0);

    let spent = t.batch(0, 2, &|| true);
    assert!(spent.stopped && spent.budget_exhausted);
    assert_eq!((spent.processed, spent.slots_attempted), (2, 2));
    assert_eq!(spent.matches.len(), 2);
}

// --- what is news ----------------------------------------------------------

/// An identity that has caught up, so what comes now is news to it.
fn caught_up() -> (TestApp, String) {
    let (t, me) = TestApp::with_me();
    t.pass();
    (t, me)
}

#[test]
fn a_new_message_for_an_identity_that_had_caught_up_is_news_once() {
    let (t, me) = caught_up();
    t.receive_from_a_block_made(1, 60);
    assert_eq!(t.pass().arrivals, [arrival(&me, 1)]);
    assert_eq!(t.pass().arrivals, []);
}

#[test]
fn old_messages_and_those_of_a_new_identity_are_not_news() {
    let (t, me) = TestApp::with_me();
    t.receive_from_a_block_made(1, 60);
    let outcome = t.pass();
    assert_eq!((outcome.matched, outcome.arrivals.len()), (1, 0));

    t.receive_from_a_block_made(2, NOTIFY_RECENCY_WINDOW_SECS + 3_600);
    let outcome = t.pass();
    assert_eq!((outcome.matched, outcome.arrivals.len()), (1, 0));
    assert_eq!(t.hashes(&me).len(), 2);
}

#[test]
fn a_message_from_a_blocked_sender_is_not_news() {
    let (t, me) = caught_up();
    let conn = t.db().get().unwrap();
    db_inbox::block_sender(&conn, &signer(STRANGER), true).unwrap();
    let height = (crate::db::now_secs() - 60 - block_time(0)) / 20;
    let height = u64::try_from(height).unwrap();
    let spam = Fixture::sealed(b"spam", &[ME]).signed_by(STRANGER);
    let mail = Fixture::sealed(b"mail", &[ME]).signed_by(WORK);
    take(
        &t.db(),
        &[spam.row(&tx(1), height), mail.row(&tx(2), height)],
    );
    let outcome = t.pass();
    assert_eq!(outcome.matched, 2);
    assert_eq!(outcome.arrivals, [arrival(&me, 2)]);
}

#[test]
fn a_pass_that_fails_later_still_tells_what_it_found() {
    let (t, me) = caught_up();
    let count = INBOX_SCAN_BATCH as u32 + 1;
    (0..count).for_each(|n| t.receive_from_a_block_made(n, 60));
    // The vault is locked once the first batch is stored, before the second.
    let asked = std::cell::Cell::new(0);
    let outcome = run_pass(&t.state(), u64::MAX, &|| {
        asked.set(asked.get() + 1);
        if asked.get() == count + 1 {
            t.state().lock_session();
        }
        true
    });
    assert!(
        matches!(outcome.end, PassEnd::Failed(_)),
        "{:?}",
        outcome.end
    );
    assert_eq!(outcome.arrivals.len(), INBOX_SCAN_BATCH);
    assert_eq!(t.hashes(&me).len(), INBOX_SCAN_BATCH);
}

// --- what the notification says --------------------------------------------

fn arrival(identity_id: &str, n: u32) -> InboxArrival {
    InboxArrival {
        identity_id: identity_id.to_string(),
        tx_hash: tx(n),
    }
}

/// What is said of `arrivals` when the user wants `tier`, in English.
fn said(t: &TestApp, tier: NotificationTier, arrivals: &[InboxArrival]) -> Option<String> {
    let state = t.state();
    state.settings().set_locale(LocalePreference::En).unwrap();
    state.settings().set_notification_tier(tier).unwrap();
    of_messages(&state, state.unlock_generation(), arrivals).map(|notice| notice.body)
}

#[test]
fn a_notification_names_the_identity_only_when_the_user_wants_it() {
    let (t, me) = TestApp::with_me();
    let one = [arrival(&me, 1)];
    let discreet = said(&t, NotificationTier::Generic, &one).unwrap();
    let detailed = said(&t, NotificationTier::Detailed, &one).unwrap();
    assert!(
        !discreet.contains("Me") && detailed.contains("Me"),
        "{discreet}, {detailed}"
    );
}

#[test]
fn messages_that_come_together_are_one_notification() {
    let (t, me) = TestApp::with_me();
    let work = t.import_identity(WORK, "Work");
    let mine = [arrival(&me, 1), arrival(&me, 2)];
    let tier = NotificationTier::Detailed;
    let several = said(&t, tier, &mine).unwrap();
    assert!(several.contains("Me"));
    assert_ne!(Some(several), said(&t, tier, &mine[..1]));
    // Of several identities none is named, also when it is one record.
    let both = said(&t, tier, &[arrival(&me, 1), arrival(&work, 1)]).unwrap();
    assert!(!both.contains("Me") && !both.contains("Work"), "{both}");
    assert_eq!(said(&t, tier, &[]), None);
}

#[test]
fn a_notification_leads_to_the_record_when_it_is_about_one() {
    let (t, me) = TestApp::with_me();
    let work = t.import_identity(WORK, "Work");
    let about = |arrivals: &[InboxArrival]| {
        let state = t.state();
        let notice = of_messages(&state, state.unlock_generation(), arrivals);
        notice.unwrap().subject
    };
    let inbox = |tx_hash| Subject::Inbox { tx_hash };
    let one_record = [arrival(&me, 1), arrival(&work, 1)];
    assert_eq!(about(&one_record), inbox(Some(tx(1))));
    assert_eq!(about(&[arrival(&me, 1), arrival(&me, 2)]), inbox(None));
}

#[test]
fn nobody_is_named_once_the_vault_was_locked_since() {
    let (t, me) = TestApp::with_me();
    let tier = NotificationTier::Detailed;
    let one = [arrival(&me, 1)];
    let named = said(&t, tier, &one);
    let state = t.state();
    // As if it had been locked and opened again.
    let before = state.unlock_generation().wrapping_sub(1);
    let since = of_messages(&state, before, &one).map(|notice| notice.body);
    assert_ne!(since, named);
    assert_eq!(since, said(&t, NotificationTier::Generic, &one));
    state.settings().set_notification_tier(tier).unwrap();
    state.lock_session();
    let locked = of_messages(&state, state.unlock_generation(), &one);
    assert_eq!(locked.map(|notice| notice.body), since);
}
