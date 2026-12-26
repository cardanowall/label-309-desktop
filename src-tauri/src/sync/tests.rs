//! Reading a feed, against a gateway that keeps records and pages through them as
//! the real one does.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};

use cardanowall::client::errors::{Label309HttpError, ProblemDetails};
use cardanowall::client::{
    ClientError, HttpErrorKind, RecordResource, RecordsListInput, RecordsListResponse,
};
use cardanowall::verifier::fetch::OutboundError;

use crate::chain::FINAL_DEPTH;
use crate::db::feeds::{self, Feed};
use crate::db::{records, Database};
use crate::fixtures::{self, database, tx, Fixture};
use crate::network::DeploymentNetwork;
use crate::provider::NoKey;
use crate::worker::CancellationToken;

use super::{
    run_turn, FeedError, FeedSource, SyncConnectivity, TurnOutcome, WorkerFeedSource,
    MAX_ROWS_OF_ONE_BLOCK, PAGES_PER_TURN, RECHECK_PAGE_INTERVAL, RECHECK_ROUND_INTERVAL,
    TOP_INTERVAL,
};

const MAINNET: DeploymentNetwork = DeploymentNetwork::Mainnet;
const ADDRESS: &str = "https://gateway.example/api/v1";
/// So far apart that a block is final when the next with a record comes.
const APART: u64 = 100;
/// Some time after the blocks of the tests.
const NOW: i64 = 1_900_000_000;

/// A gateway: its records by block height and transaction, and what it was asked.
struct Gateway {
    state: Mutex<State>,
    page_size: usize,
}

#[derive(Default)]
struct State {
    records: BTreeMap<(u64, String), RecordResource>,
    tip: u64,
    /// Cursors of another epoch are refused.
    epoch: u32,
    /// Answers with an error once this many more pages were served.
    fails_after: Option<(usize, fn() -> ClientError)>,
    asked: Vec<RecordsListInput>,
}

impl Gateway {
    fn new(page_size: usize) -> Self {
        Self {
            state: Mutex::default(),
            page_size,
        }
    }

    /// Put the record `n` into the block at `height`.
    fn add(&self, n: u32, height: u64) {
        let row = Fixture::open(&n.to_be_bytes()).row(&tx(n), height);
        let mut state = self.state.lock().unwrap();
        state.records.insert((height, tx(n)), row);
        state.tip = state.tip.max(height + 14);
    }

    /// Replace the blocks above `height`. Of their records those that `stays` are in the
    /// block `at` then, and the others are in none.
    fn replace_above(&self, height: u64, at: u64, mut stays: impl FnMut(&str) -> bool) {
        let mut state = self.state.lock().unwrap();
        let replaced = state.records.split_off(&(height + 1, String::new()));
        for ((_, tx), mut row) in replaced {
            if stays(&tx) {
                row.block_height = Some(at);
                state.records.insert((at, tx), row);
            }
        }
    }

    fn change(&self, change: impl FnOnce(&mut State)) {
        change(&mut self.state.lock().unwrap());
    }

    fn fail_after(&self, pages: usize, error: fn() -> ClientError) {
        self.change(|state| state.fails_after = Some((pages, error)));
    }

    /// The pages served since the last question.
    fn pages_served(&self) -> usize {
        std::mem::take(&mut self.state.lock().unwrap().asked).len()
    }

    /// Everything it has, as a set of hashes.
    fn hashes(&self) -> BTreeSet<String> {
        let state = self.state.lock().unwrap();
        state.records.keys().map(|(_, tx)| tx.clone()).collect()
    }
}

impl FeedSource for Gateway {
    fn list(&self, input: &RecordsListInput) -> Result<RecordsListResponse, FeedError> {
        let mut state = self.state.lock().unwrap();
        if let Some((pages, error)) = state.fails_after {
            if pages == 0 {
                state.fails_after = None;
                return Err(error().into());
            }
            state.fails_after = Some((pages - 1, error));
        }
        state.asked.push(input.clone());
        // A cursor is the epoch and the last row it stands below.
        let below = match &input.cursor {
            None => None,
            Some(cursor) => {
                let mut parts = cursor.split(':');
                if parts.next() != Some(state.epoch.to_string().as_str()) {
                    return Err(http(400).into());
                }
                let height: u64 = parts.next().unwrap().parse().unwrap();
                Some((height, parts.next().unwrap().to_string()))
            }
        };
        let mut rows = state
            .records
            .iter()
            .rev()
            .filter(|(place, _)| below.as_ref().is_none_or(|below| *place < below));
        let page: Vec<_> = rows.by_ref().take(self.page_size).collect();
        let has_more = rows.next().is_some();
        let next_cursor = page
            .last()
            .filter(|_| has_more)
            .map(|((height, tx), _)| format!("{}:{height}:{tx}", state.epoch));
        Ok(RecordsListResponse {
            object: "list".to_string(),
            data: page.into_iter().map(|(_, row)| row.clone()).collect(),
            has_more,
            next_cursor,
            url: "/records".to_string(),
            tip_block_height: Some(state.tip),
        })
    }
}

fn http(status: u16) -> ClientError {
    ClientError::Http(Box::new(Label309HttpError {
        problem: ProblemDetails {
            r#type: "about:blank".to_string(),
            title: String::new(),
            status,
            detail: String::new(),
            code: String::new(),
            trace_id: String::new(),
            errors: None,
            instance: None,
            extensions: serde_json::Map::new(),
        },
        request_id: String::new(),
        retry_after_seconds: None,
        kind: HttpErrorKind::ValidationFailed,
    }))
}

fn no_connection() -> ClientError {
    ClientError::Outbound(OutboundError::Transport {
        url: ADDRESS.to_string(),
        message: "connection refused".to_string(),
    })
}

fn turn_at(db: &Database, gateway: &Gateway, now: i64) -> TurnOutcome {
    let cancel = CancellationToken::new();
    run_turn(db, ADDRESS, MAINNET, gateway, &cancel, now).expect("the database works")
}

fn turn(db: &Database, gateway: &Gateway) -> TurnOutcome {
    turn_at(db, gateway, NOW)
}

/// The hashes of the records that are here.
fn stored(db: &Database) -> BTreeSet<String> {
    stored_from(db, ADDRESS)
}

/// The hashes of the records of the feed at `address`.
fn stored_from(db: &Database, address: &str) -> BTreeSet<String> {
    let conn = db.get().unwrap();
    let Some(feed) = feeds::get(&conn, address, MAINNET).unwrap() else {
        return BTreeSet::new();
    };
    records::browse(&conn, feed.shown(), &Default::default(), None, -1)
        .unwrap()
        .into_iter()
        .map(|record| record.tx_hash)
        .collect()
}

#[test]
fn the_first_turn_reads_all_there_is() {
    let (_dir, db) = database();
    let gateway = Gateway::new(3);
    (0..10).for_each(|n| gateway.add(n, 100 + u64::from(n)));
    let outcome = turn(&db, &gateway);
    assert_eq!(outcome.connectivity, SyncConnectivity::Online);
    assert_eq!((outcome.inserted, outcome.pages), (10, 4));
    assert!(!outcome.more_to_read);
    assert_eq!(outcome.feed.read_to_height, Some(109));
    assert_eq!(outcome.feed.tip_height, Some(123));
    assert_eq!(outcome.feed.synced_at, Some(NOW));
    assert_eq!(stored(&db), gateway.hashes());
}

#[test]
fn an_empty_gateway_is_read_to_its_end() {
    let (_dir, db) = database();
    let outcome = turn(&db, &Gateway::new(3));
    assert_eq!(outcome.connectivity, SyncConnectivity::Online);
    assert_eq!(outcome.feed.read_to_height, Some(0));
}

#[test]
fn the_next_turn_reads_down_to_what_is_known_and_no_further() {
    let (_dir, db) = database();
    let gateway = Gateway::new(3);
    (0..30).for_each(|n| gateway.add(n, APART * u64::from(n)));
    turn(&db, &gateway);
    gateway.pages_served();

    // Nothing new: one page tells.
    assert_eq!(turn(&db, &gateway).inserted, 0);
    assert_eq!(gateway.pages_served(), 1);

    (30..37).for_each(|n| gateway.add(n, APART * u64::from(n)));
    let outcome = turn(&db, &gateway);
    assert_eq!(outcome.inserted, 7);
    assert_eq!(gateway.pages_served(), 3);
    assert_eq!(outcome.feed.read_to_height, Some(3_600));
    assert_eq!(stored(&db), gateway.hashes());
}

#[test]
fn a_record_added_to_the_block_that_was_the_newest_is_read() {
    let (_dir, db) = database();
    let gateway = Gateway::new(2);
    (0..3).for_each(|n| gateway.add(n, 100));
    turn(&db, &gateway);
    // More of the same block than fits on a page, whatever their order in it.
    (3..12).for_each(|n| gateway.add(n, 100));
    turn(&db, &gateway);
    assert_eq!(stored(&db), gateway.hashes());
}

#[test]
fn a_long_first_reading_lets_others_in_and_goes_on() {
    let (_dir, db) = database();
    let gateway = Gateway::new(1);
    let total = PAGES_PER_TURN * 2 + 5;
    (0..total).for_each(|n| gateway.add(n, APART * u64::from(n)));

    let first = turn(&db, &gateway);
    assert!(first.more_to_read);
    assert_eq!(first.pages, PAGES_PER_TURN);
    assert_eq!(first.feed.read_to_height, None);

    // What comes on top meanwhile is read before the rest, but not at every turn.
    gateway.add(500, 10_000);
    let second = turn_at(&db, &gateway, NOW + TOP_INTERVAL - 1);
    assert!(second.more_to_read);
    assert!(!stored(&db).contains(&tx(500)));
    let third = turn_at(&db, &gateway, NOW + TOP_INTERVAL);
    assert!(!third.more_to_read);
    assert_eq!(third.feed.read_to_height, Some(10_000));
    assert_eq!(stored(&db), gateway.hashes());
}

#[test]
fn more_on_top_than_one_turn_reads_is_read_all_the_same() {
    let (_dir, db) = database();
    let gateway = Gateway::new(1);
    let share = PAGES_PER_TURN;
    (0..share + 5).for_each(|n| gateway.add(n, APART * u64::from(n)));
    assert!(turn(&db, &gateway).feed.walk.is_some());

    // The app was closed for long: two and a half turns of new records.
    (0..share * 5 / 2).for_each(|n| gateway.add(1_000 + n, APART * u64::from(1_000 + n)));
    let later = NOW + TOP_INTERVAL;
    for _ in 0..2 {
        let cut = turn_at(&db, &gateway, later);
        assert_eq!((cut.pages, cut.inserted), (share, share as usize));
        assert!(cut.feed.above.is_some());
    }
    gateway.add(9_000, APART * 9_000);
    let whole = turn_at(&db, &gateway, later);
    assert!(!whole.more_to_read);
    assert_eq!((whole.feed.walk, whole.feed.above), (None, None));
    turn_at(&db, &gateway, later);
    assert_eq!(stored(&db), gateway.hashes());
}

#[test]
fn a_reading_cut_short_at_any_page_leaves_nothing_out() {
    // The connection fails after `pages`, first in a first reading, then in a later
    // one, while the gateway goes on.
    for pages in 0..6 {
        let (_dir, db) = database();
        let gateway = Gateway::new(2);
        (0..9).for_each(|n| gateway.add(n, u64::from(n / 2)));
        for round in 1..=3u32 {
            gateway.fail_after(pages, no_connection);
            let cut = turn_at(&db, &gateway, NOW + i64::from(round) * TOP_INTERVAL);
            let has_failed = gateway.state.lock().unwrap().fails_after.is_none();
            assert_eq!(
                cut.connectivity,
                if has_failed {
                    SyncConnectivity::Offline
                } else {
                    SyncConnectivity::Online
                },
                "whatever was read before"
            );
            let more = round * 100..round * 100 + 7;
            more.for_each(|n| gateway.add(n, u64::from(n)));
        }
        gateway.change(|state| state.fails_after = None);
        let whole = turn_at(&db, &gateway, NOW + 4 * TOP_INTERVAL);
        assert!(whole.feed.walk.is_none());
        // What came on top of the last walk above is for the next turn.
        turn_at(&db, &gateway, NOW + 5 * TOP_INTERVAL);
        assert_eq!(stored(&db), gateway.hashes(), "cut after {pages}");
    }
}

#[test]
fn nothing_is_ever_left_out_whatever_happens_between_the_pages() {
    // A gateway that grows on top and fails at random, read by pages of any size.
    let (_dir, db) = database();
    for seed in 0..60u32 {
        let mut state = u64::from(seed) + 1;
        let mut random = move |below: u64| {
            // Numerical Recipes' constants; any mixing would do.
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_013_904_223);
            (state >> 33) % below
        };
        let gateway = Gateway::new(1 + random(4) as usize);
        let address = format!("https://gateway-{seed}.example");
        let cancel = CancellationToken::new();
        let mut now = NOW;
        let mut read = |seconds: u64| {
            now += seconds as i64;
            run_turn(&db, &address, MAINNET, &gateway, &cancel, now).unwrap()
        };
        let (mut n, mut height) = (seed * 1_000, 100);
        for _ in 0..12 {
            for _ in 0..random(6) {
                height += random(2);
                gateway.add(n, height);
                n += 1;
            }
            if random(4) == 0 {
                // The chain replaces its newest blocks. Some of what was in them comes again.
                gateway.replace_above(height.saturating_sub(FINAL_DEPTH), height + 1, |_| {
                    random(2) == 0
                });
                height += 1;
            }
            if random(2) == 0 {
                gateway.fail_after(random(5) as usize, no_connection);
            }
            read(random(2 * TOP_INTERVAL as u64));
        }
        gateway.change(|state| state.fails_after = None);
        let turns = (0..100).take_while(|_| read(1).more_to_read).count();
        assert!(turns < 100, "seed {seed}: never at the end");
        read(0);
        assert_eq!(stored_from(&db, &address), gateway.hashes(), "seed {seed}");
    }
}

#[test]
fn what_the_chain_has_replaced_goes_away() {
    let (_dir, db) = database();
    let gateway = Gateway::new(3);
    (0..12).for_each(|n| gateway.add(n, 100 + u64::from(n)));
    turn(&db, &gateway);
    // Of the newest blocks one record comes again, in a later one.
    gateway.replace_above(105, 115, |hash| hash == tx(8));
    let outcome = turn(&db, &gateway);
    assert_eq!((outcome.moved, outcome.removed), (1, 5));
    assert!(outcome.has_changed_records());
    assert_eq!(stored(&db), gateway.hashes());
}

#[test]
fn the_newest_record_goes_away_too_when_the_chain_drops_it() {
    for (n, page_size) in [(4, 10), (4, 2), (1, 10)] {
        let (_dir, db) = database();
        let gateway = Gateway::new(page_size);
        (0..n).for_each(|n| gateway.add(n, 100 + u64::from(n)));
        turn(&db, &gateway);
        gateway.replace_above(99 + u64::from(n) - 1, 0, |_| false);
        // An older answer knows less: it says nothing of what is above.
        let tip = gateway.state.lock().unwrap().tip;
        for tip in [tip - 1, 50, 50] {
            gateway.change(|state| state.tip = tip);
            assert_eq!(turn(&db, &gateway).removed, 0);
        }
        gateway.change(|state| state.tip = tip);
        assert_eq!(turn(&db, &gateway).removed, 1);
        assert_eq!(stored(&db), gateway.hashes());
    }
}

#[test]
fn a_record_that_is_gone_from_far_below_is_found_out_by_the_recheck() {
    let (_dir, db) = database();
    let gateway = Gateway::new(5);
    (0..20).for_each(|n| gateway.add(n, 100 * u64::from(n)));
    turn(&db, &gateway);
    gateway.change(|state| state.records.retain(|(height, _), _| *height != 300));
    turn(&db, &gateway);
    assert!(stored(&db).contains(&tx(3)));
    for page in 0..5 {
        let due = NOW + RECHECK_ROUND_INTERVAL + page * RECHECK_PAGE_INTERVAL;
        turn_at(&db, &gateway, due);
    }
    assert_eq!(stored(&db), gateway.hashes());
}

#[test]
fn a_row_that_says_nothing_of_use_is_no_record_that_is_gone() {
    let (_dir, db) = database();
    let gateway = Gateway::new(10);
    (0..5).for_each(|n| gateway.add(n, 100 + u64::from(n)));
    turn(&db, &gateway);
    gateway.change(|state| {
        let row = state.records.values_mut().nth(2).unwrap();
        row.block_time = Some("yesterday".to_string());
    });
    assert_eq!(turn(&db, &gateway).removed, 0);
    assert_eq!(stored(&db), gateway.hashes());
}

#[test]
fn a_record_added_far_below_the_top_is_found_by_the_recheck() {
    let (_dir, db) = database();
    let gateway = Gateway::new(5);
    (0..20).for_each(|n| gateway.add(n, APART * u64::from(n)));
    turn(&db, &gateway);
    gateway.add(99, APART * 3);
    gateway.pages_served();

    // Not before its time.
    turn_at(&db, &gateway, NOW + RECHECK_ROUND_INTERVAL - 1);
    assert_eq!(gateway.pages_served(), 1);

    // Then a page at a time, with nothing in between.
    let started = NOW + RECHECK_ROUND_INTERVAL;
    for page in 0..5 {
        assert!(!stored(&db).contains(&tx(99)), "before page {page}");
        let due = started + page * RECHECK_PAGE_INTERVAL;
        turn_at(&db, &gateway, due);
        assert_eq!(gateway.pages_served(), 2);
        turn_at(&db, &gateway, due + RECHECK_PAGE_INTERVAL - 1);
        assert_eq!(gateway.pages_served(), 1);
        if stored(&db).contains(&tx(99)) {
            break;
        }
    }
    assert_eq!(stored(&db), gateway.hashes());
}

#[test]
fn the_recheck_ends_and_starts_over_a_day_later() {
    let (_dir, db) = database();
    let gateway = Gateway::new(5);
    (0..12).for_each(|n| gateway.add(n, APART * u64::from(n)));
    turn(&db, &gateway);
    let started = NOW + RECHECK_ROUND_INTERVAL;
    let mut now = started;
    while turn_at(&db, &gateway, now).feed.recheck.is_some() {
        now += RECHECK_PAGE_INTERVAL;
    }
    assert_eq!(now, started + 2 * RECHECK_PAGE_INTERVAL);
    gateway.pages_served();
    turn_at(&db, &gateway, started + RECHECK_ROUND_INTERVAL - 1);
    assert_eq!(gateway.pages_served(), 1);
    turn_at(&db, &gateway, started + RECHECK_ROUND_INTERVAL);
    assert_eq!(gateway.pages_served(), 2);
}

#[test]
fn a_clock_that_was_set_back_does_not_stop_the_recheck() {
    let (_dir, db) = database();
    let gateway = Gateway::new(5);
    gateway.add(1, 100);
    turn_at(&db, &gateway, NOW + 10 * RECHECK_ROUND_INTERVAL);
    let outcome = turn_at(&db, &gateway, NOW);
    assert_eq!(outcome.feed.recheck_started_at, Some(NOW));
}

#[test]
fn a_gateway_that_lost_its_records_takes_none_from_here_and_is_read_as_it_comes_back() {
    let (_dir, db) = database();
    let gateway = Gateway::new(5);
    (0..8).for_each(|n| gateway.add(n, 1_000 + u64::from(n)));
    turn(&db, &gateway);
    let before = stored(&db);
    // Of the newest blocks nobody can tell it from a rollback.
    gateway.add(8, 9_000);
    turn(&db, &gateway);

    // It is rebuilt from the start of the chain, with cursors of its own.
    gateway.change(|state| {
        *state = State {
            epoch: 1,
            tip: 9_100,
            ..State::default()
        }
    });
    gateway.add(50, 10);
    assert_eq!(turn(&db, &gateway).feed.read_to_height, Some(10));
    // By the next turn it is several pages further, and still below where it was.
    (51..80).for_each(|n| gateway.add(n, 250 + u64::from(n)));
    let outcome = turn(&db, &gateway);
    assert_eq!(outcome.feed.read_to_height, Some(329));
    let mut all = gateway.hashes();
    all.extend(before);
    assert_eq!(stored(&db), all);
}

#[test]
fn a_gateway_that_lost_its_top_during_a_walk_is_read_as_it_comes_back() {
    let (_dir, db) = database();
    let gateway = Gateway::new(1);
    (0..PAGES_PER_TURN * 2).for_each(|n| gateway.add(n, 100 + u64::from(n)));
    assert!(turn(&db, &gateway).more_to_read);
    // Its newest blocks are gone, those the walk has read and some it has not.
    gateway.change(|state| state.records.retain(|(height, _), _| *height < 110));
    let shrunk = turn_at(&db, &gateway, NOW + TOP_INTERVAL);
    assert_eq!(shrunk.feed.read_to_height, Some(109));
    // They come back, with one the gateway did not have before.
    (10..PAGES_PER_TURN * 2).for_each(|n| gateway.add(n, 100 + u64::from(n)));
    gateway.add(500, 112);
    while turn(&db, &gateway).more_to_read {}
    assert_eq!(stored(&db), gateway.hashes());
}

#[test]
fn a_block_longer_than_a_turn_holds_up_neither_the_walk_nor_the_recheck() {
    // At any pace of the turns: many within the interval of the top, one, or less.
    for pace in [1, TOP_INTERVAL, 10 * TOP_INTERVAL] {
        // Its length may fit the turns exactly.
        for length in [PAGES_PER_TURN, 2 * PAGES_PER_TURN, 3 * PAGES_PER_TURN + 1] {
            let (_dir, db) = database();
            let gateway = Gateway::new(1);
            (0..length).for_each(|n| gateway.add(n, 100));
            (length..length + 5).for_each(|n| gateway.add(n, u64::from(n - length)));
            let turn = |n: i64| turn_at(&db, &gateway, NOW + n * pace);
            let turns = (0..30).take_while(|n| turn(*n).more_to_read).count();
            assert!(turns < 30, "pace {pace}, length {length}: never at the end");
            assert_eq!(stored(&db), gateway.hashes());
            // It is read again and again, and the recheck still gets its page.
            let later = NOW + RECHECK_ROUND_INTERVAL + 30 * pace;
            let rechecks =
                (0..30).any(|n| turn_at(&db, &gateway, later + n).feed.recheck.is_some());
            assert!(rechecks, "pace {pace}, length {length}: no recheck");
        }
    }
}

/// A gateway whose pages lead nowhere: `answer` makes them of the pages of a sound one.
struct Astray<'a, F>(&'a Gateway, F);

impl<F: Fn(RecordsListResponse) -> RecordsListResponse + Send> FeedSource for Astray<'_, F> {
    fn list(&self, _input: &RecordsListInput) -> Result<RecordsListResponse, FeedError> {
        self.0.list(&RecordsListInput::default()).map(&self.1)
    }
}

/// How many pages it takes until a feed that leads nowhere is given up, and with it
/// the turns that would start at once.
fn pages_until_given_up(source: &dyn FeedSource) -> u32 {
    let (_dir, db) = database();
    let cancel = CancellationToken::new();
    let mut pages = 0;
    for _ in 0..2 * MAX_ROWS_OF_ONE_BLOCK {
        let outcome = run_turn(&db, ADDRESS, MAINNET, source, &cancel, NOW).unwrap();
        pages += outcome.pages;
        assert_eq!(outcome.feed.read_to_height, None, "it was not read");
        if !outcome.more_to_read {
            assert_eq!(outcome.connectivity, SyncConnectivity::Degraded);
            assert_eq!(outcome.feed.walk, None);
            return pages;
        }
    }
    panic!("never given up");
}

#[test]
fn a_feed_that_leads_nowhere_is_given_up() {
    let gateway = Gateway::new(100);
    (0..200).for_each(|n| gateway.add(n, 100 + u64::from(n)));
    let counter = std::sync::atomic::AtomicU32::new(0);
    let repeated = |page: RecordsListResponse| RecordsListResponse {
        // The cursor is another one every time, the rows are the same.
        next_cursor: Some(
            counter
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
                .to_string(),
        ),
        ..page
    };
    assert_eq!(pages_until_given_up(&Astray(&gateway, repeated)), 1);

    // "There is more", and not where.
    let nowhere = |page: RecordsListResponse| RecordsListResponse {
        next_cursor: None,
        ..page
    };
    assert_eq!(pages_until_given_up(&Astray(&gateway, nowhere)), 0);

    let upside_down = |mut page: RecordsListResponse| {
        page.data.reverse();
        page
    };
    assert_eq!(pages_until_given_up(&Astray(&gateway, upside_down)), 0);

    // One block could be that long, up to a point.
    let block = Gateway::new(100);
    (0..200).for_each(|n| block.add(n, 100));
    let most = MAX_ROWS_OF_ONE_BLOCK as u32 / 100;
    assert_eq!(pages_until_given_up(&Astray(&block, |page| page)), most);
}

#[test]
fn a_turn_that_was_overtaken_does_not_take_the_next_one_back() {
    /// Another turn reads the same feed while this one waits for its page.
    struct Overtaken<'a>(&'a Database, &'a Gateway);
    impl FeedSource for Overtaken<'_> {
        fn list(&self, input: &RecordsListInput) -> Result<RecordsListResponse, FeedError> {
            let page = self.1.list(input);
            assert!(!turn(self.0, self.1).more_to_read);
            page
        }
    }
    let (_dir, db) = database();
    let gateway = Gateway::new(2);
    (0..6).for_each(|n| gateway.add(n, 100 + u64::from(n)));
    let cancel = CancellationToken::new();
    let source = Overtaken(&db, &gateway);
    let late = run_turn(&db, ADDRESS, MAINNET, &source, &cancel, NOW).unwrap();
    assert_eq!(late.pages, 0);
    let conn = db.get().unwrap();
    let feed = feeds::get(&conn, ADDRESS, MAINNET).unwrap().unwrap();
    assert_eq!((feed.walk, feed.read_to_height), (None, Some(105)));
}

#[test]
fn a_cursor_the_gateway_no_longer_takes_costs_only_a_reading() {
    let (_dir, db) = database();
    let gateway = Gateway::new(1);
    (0..PAGES_PER_TURN + 5).for_each(|n| gateway.add(n, 100 + u64::from(n)));
    assert!(turn(&db, &gateway).more_to_read);
    gateway.change(|state| state.epoch = 1);
    let outcome = turn(&db, &gateway);
    assert_eq!(outcome.feed.walk, None);
    while turn(&db, &gateway).more_to_read {}
    assert_eq!(stored(&db), gateway.hashes());

    // The same for the recheck.
    let later = NOW + RECHECK_ROUND_INTERVAL;
    assert!(turn_at(&db, &gateway, later).feed.recheck.is_some());
    gateway.change(|state| state.epoch = 2);
    let outcome = turn_at(&db, &gateway, later + RECHECK_PAGE_INTERVAL);
    assert_eq!(outcome.connectivity, SyncConnectivity::Online);
    assert_eq!(outcome.feed.recheck, None);
}

#[test]
fn another_gateway_is_read_from_its_top_and_changes_nothing_of_the_first() {
    let (_dir, db) = database();
    let one = Gateway::new(5);
    (0..8).for_each(|n| one.add(n, APART * u64::from(n)));
    turn(&db, &one);

    // Behind the first, with one record the first does not have.
    let two = Gateway::new(5);
    (0..5).for_each(|n| two.add(n, APART * u64::from(n)));
    two.add(77, APART / 2);
    let cancel = CancellationToken::new();
    let other = "https://other.example/api/v1";
    let outcome = run_turn(&db, other, MAINNET, &two, &cancel, NOW).unwrap();
    assert_eq!((outcome.inserted, outcome.moved), (6, 0));
    assert_eq!(outcome.feed.read_to_height, Some(400));
    assert_eq!(stored(&db), one.hashes());
    assert_eq!(stored_from(&db, other), two.hashes());

    // Back at the first, reading goes on where it was.
    one.pages_served();
    assert_eq!(turn(&db, &one).inserted, 0);
    assert_eq!(one.pages_served(), 1);
}

#[test]
fn one_address_on_two_chains_has_two_positions() {
    let (_dir, db) = database();
    let gateway = Gateway::new(5);
    gateway.add(1, 100);
    turn(&db, &gateway);
    let test_net = Gateway::new(5);
    test_net.add(2, 7);
    let cancel = CancellationToken::new();
    let preprod = DeploymentNetwork::Preprod;
    let outcome = run_turn(&db, ADDRESS, preprod, &test_net, &cancel, NOW).unwrap();
    assert_eq!(outcome.feed.read_to_height, Some(7));
    let conn = db.get().unwrap();
    let main: Feed = feeds::get(&conn, ADDRESS, MAINNET).unwrap().unwrap();
    assert_eq!(main.read_to_height, Some(100));
}

#[test]
fn a_gateway_that_does_not_answer_changes_nothing() {
    let (_dir, db) = database();
    let gateway = Gateway::new(5);
    gateway.add(1, 100);
    for (error, connectivity) in [
        (
            no_connection as fn() -> ClientError,
            SyncConnectivity::Offline,
        ),
        (|| http(400), SyncConnectivity::Degraded),
    ] {
        gateway.fail_after(0, error);
        let outcome = turn(&db, &gateway);
        assert_eq!(outcome.connectivity, connectivity);
        assert_eq!(outcome.feed.synced_at, None);
        assert_eq!(stored(&db), BTreeSet::new());
    }
    assert_eq!(turn(&db, &gateway).inserted, 1);
}

#[test]
fn a_page_that_arrives_after_the_stop_is_dropped() {
    struct StoppedMeanwhile<'a>(&'a Gateway, CancellationToken);
    impl FeedSource for StoppedMeanwhile<'_> {
        fn list(&self, input: &RecordsListInput) -> Result<RecordsListResponse, FeedError> {
            let page = self.0.list(input);
            self.1.cancel();
            page
        }
    }
    let (_dir, db) = database();
    let gateway = Gateway::new(5);
    gateway.add(1, 100);
    let cancel = CancellationToken::new();
    let source = StoppedMeanwhile(&gateway, cancel.clone());
    let outcome = run_turn(&db, ADDRESS, MAINNET, &source, &cancel, NOW).unwrap();
    assert_eq!(outcome.pages, 0);
    assert_eq!(stored(&db), BTreeSet::new());
}

#[test]
fn only_records_in_blocks_are_asked_for() {
    // Without a range the gateway shows the caller's own publications on top, from
    // blocks above some it has not indexed yet, and those would be passed over.
    let (_dir, db) = database();
    let gateway = Gateway::new(2);
    (0..5).for_each(|n| gateway.add(n, 100 + u64::from(n)));
    turn_at(&db, &gateway, NOW);
    turn_at(&db, &gateway, NOW + RECHECK_ROUND_INTERVAL);
    let state = gateway.state.lock().unwrap();
    assert!(state.asked.iter().all(|input| input.from_block == Some(0)));
}

#[test]
fn a_newer_version_reads_what_the_one_before_could_not() {
    let (_dir, db) = database();
    let gateway = Gateway::new(5);
    gateway.change(|state| {
        let row = fixtures::row_of(b"\xff", &tx(1), 100);
        state.records.insert((100, tx(1)), row);
    });
    turn(&db, &gateway);
    assert_eq!(stored(&db), BTreeSet::new());
    let conn = db.get().unwrap();
    conn.execute(
        "UPDATE unreadable_record SET metadata_cbor = ?1",
        [Fixture::open(b"new").cbor()],
    )
    .unwrap();
    conn.execute("UPDATE feed SET tried_by_version = '0.0.0'", [])
        .unwrap();
    // Even while the gateway does not answer.
    gateway.fail_after(0, no_connection);
    assert_eq!(turn(&db, &gateway).inserted, 1);
    assert_eq!(stored(&db), BTreeSet::from([tx(1)]));
}

#[test]
fn what_a_newer_version_can_read_is_told_of_if_the_database_then_fails() {
    let (_dir, db) = database();
    let gateway = Gateway::new(5);
    gateway.change(|state| {
        let row = fixtures::row_of(b"\xff", &tx(1), 100);
        state.records.insert((100, tx(1)), row);
    });
    turn(&db, &gateway);
    let conn = db.get().unwrap();
    conn.execute(
        "UPDATE unreadable_record SET metadata_cbor = ?1",
        [Fixture::open(b"new").cbor()],
    )
    .unwrap();
    // Nothing can be written about the feed itself any more.
    conn.execute_batch(
        "UPDATE feed SET tried_by_version = '0.0.0';
         CREATE TRIGGER records.stuck BEFORE UPDATE ON feed
         BEGIN SELECT RAISE(ABORT, 'stuck'); END;",
    )
    .unwrap();
    let outcome = turn(&db, &gateway);
    assert_eq!((outcome.inserted, outcome.pages), (1, 0));
    assert!(outcome.has_changed_records());
}

#[test]
fn a_gateway_that_never_gives_the_second_page_is_not_taken_for_one_that_was_read() {
    let (_dir, db) = database();
    let gateway = Gateway::new(2);
    (0..6).for_each(|n| gateway.add(n, APART * u64::from(n)));
    for _ in 0..3 {
        gateway.fail_after(1, || http(400));
        let outcome = turn(&db, &gateway);
        assert_eq!(outcome.pages, 1);
        assert_eq!(outcome.connectivity, SyncConnectivity::Degraded);
        assert_eq!(outcome.feed.read_to_height, None);
    }
    assert_eq!(turn(&db, &gateway).connectivity, SyncConnectivity::Online);
    assert_eq!(stored(&db), gateway.hashes());

    // The slow walk is another matter: what is new was read to the end.
    gateway.fail_after(1, no_connection);
    let outcome = turn_at(&db, &gateway, NOW + RECHECK_ROUND_INTERVAL);
    assert!(gateway.state.lock().unwrap().fails_after.is_none());
    assert_eq!(outcome.connectivity, SyncConnectivity::Online);
}

#[test]
fn a_full_disk_keeps_the_records_out_until_there_is_room() {
    let (_dir, db) = database();
    let gateway = Gateway::new(2);
    (0..4).for_each(|n| gateway.add(n, APART * u64::from(n)));
    let full = db.clone().on_disk(|_| Ok(10));
    let outcome = turn(&full, &gateway);
    assert_eq!(outcome.connectivity, SyncConnectivity::NotStored);
    assert!(!outcome.more_to_read, "trying at once would not help");
    assert_eq!((outcome.pages, stored(&db).len()), (0, 0));

    assert_eq!(turn(&db, &gateway).inserted, 4);
    // Where nothing is new, nothing is missing.
    let outcome = turn(&full, &gateway);
    assert_eq!(outcome.connectivity, SyncConnectivity::Online);
}

#[test]
fn what_was_read_before_the_database_failed_is_told_of() {
    /// The database loses a table while the gateway gives its second page.
    struct Breaking<'a>(&'a Database, &'a Gateway);
    impl FeedSource for Breaking<'_> {
        fn list(&self, input: &RecordsListInput) -> Result<RecordsListResponse, FeedError> {
            if input.cursor.is_some() {
                let conn = self.0.get().unwrap();
                conn.execute_batch("DROP TABLE IF EXISTS records.record_hash")
                    .unwrap();
            }
            self.1.list(input)
        }
    }
    let (_dir, db) = database();
    let gateway = Gateway::new(2);
    (0..4).for_each(|n| gateway.add(n, 100 + u64::from(n)));
    let cancel = CancellationToken::new();
    let source = Breaking(&db, &gateway);
    let outcome = run_turn(&db, ADDRESS, MAINNET, &source, &cancel, NOW).unwrap();
    assert_eq!(outcome.inserted, 2);
    assert!(outcome.has_changed_records());
    // The gateway is there, and it is not what has to be seen to.
    assert_eq!(outcome.connectivity, SyncConnectivity::NotStored);
    // The next turn has nothing to tell of.
    let outcome = run_turn(&db, ADDRESS, MAINNET, &source, &cancel, NOW).unwrap();
    assert!(!outcome.has_changed_records());
    assert_eq!(outcome.connectivity, SyncConnectivity::NotStored);
}

/// A gateway that gives an empty feed to whoever has the key `good`, or to everyone,
/// and which keys it was shown.
fn gateway_asking_for_a_key(everyone: bool) -> (String, Arc<Mutex<Vec<Option<String>>>>) {
    let shown = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&shown);
    let address = fixtures::answering_to(move |head| {
        let key = head.iter().find_map(|line| {
            let (name, value) = line.split_once(": ")?;
            let value = value.strip_prefix("Bearer ")?;
            name.eq_ignore_ascii_case("authorization")
                .then(|| value.to_string())
        });
        let let_in = everyone || key.as_deref() == Some("good");
        seen.lock().unwrap().push(key);
        if let_in {
            let page = serde_json::json!({
                "object": "list", "data": [], "has_more": false, "next_cursor": null,
                "scan_height": 1, "tip_height": 1,
            });
            return (200, page.to_string());
        }
        let refusal = serde_json::json!({
            "type": "about:blank", "title": "Unauthorized", "status": 401,
            "detail": "", "code": "unauthorized", "trace_id": "t",
        });
        (401, refusal.to_string())
    });
    (address, shown)
}

#[test]
fn a_feed_that_is_open_to_everyone_is_read_without_the_key() {
    let (address, shown) = gateway_asking_for_a_key(true);
    let source = WorkerFeedSource::new(address, || panic!("nobody asked for the key"));
    source.list(&RecordsListInput::default()).unwrap();
    assert_eq!(*shown.lock().unwrap(), [None]);
}

#[test]
fn a_feed_behind_a_key_is_read_with_it_for_as_long_as_there_is_one() {
    let (address, shown) = gateway_asking_for_a_key(false);
    let key = Mutex::new(Ok("good"));
    let source = WorkerFeedSource::new(address, || {
        let key = key.lock().unwrap();
        key.map(|key| zeroize::Zeroizing::new(key.to_string()))
    });
    let read = || source.list(&RecordsListInput::default());
    read().unwrap();
    read().unwrap();
    let good = || Some("good".to_string());
    // Once refused, it does not try without the key first.
    assert_eq!(*shown.lock().unwrap(), [None, good(), good()]);

    // Without a key nothing is asked of the gateway, and nothing said of a key it never
    // saw.
    for (no_key, verdict) in [
        (NoKey::Locked, SyncConnectivity::NeedsUnlock),
        (NoKey::Missing, SyncConnectivity::KeyMissing),
        (NoKey::Unavailable, SyncConnectivity::KeyUnavailable),
    ] {
        *key.lock().unwrap() = Err(no_key);
        assert_eq!(read().unwrap_err().connectivity(), verdict);
    }
    assert_eq!(shown.lock().unwrap().len(), 3);
    *key.lock().unwrap() = Ok("bad");
    let refused = read().unwrap_err();
    assert_eq!(refused.connectivity(), SyncConnectivity::KeyRejected);
}
