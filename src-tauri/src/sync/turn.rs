//! One turn of reading a gateway's feed.
//!
//! The feed is abstracted as a [`FeedSource`], so that a turn is tested against
//! scripted pages, with no network. The production source makes the blocking SDK
//! call; the whole turn runs as one job of the worker pool.

use std::cell::Cell;
use std::ops::Range;

use rusqlite::Transaction;
use zeroize::Zeroizing;

use cardanowall::client::{ClientError, RecordsListInput, RecordsListResponse};

use crate::chain::FINAL_DEPTH;
use crate::db::feeds::{self, Feed, Walk};
use crate::db::{records, Database};
use crate::network::DeploymentNetwork;
use crate::provider::client::build_client;
use crate::provider::NoKey;
use crate::worker::CancellationToken;

use super::{
    classify, SyncConnectivity, MAX_ROWS_OF_ONE_BLOCK, PAGES_PER_TURN, RECHECK_PAGE_INTERVAL,
    RECHECK_ROUND_INTERVAL, SYNC_PAGE_LIMIT, TOP_INTERVAL,
};

/// Why a page of a feed could not be had.
#[derive(Debug)]
pub enum FeedError {
    /// The call failed, or the gateway refused it.
    Client(ClientError),
    /// The gateway lets nobody read without a key, and there is none to show it.
    NoKey(NoKey),
}

impl From<ClientError> for FeedError {
    fn from(err: ClientError) -> Self {
        Self::Client(err)
    }
}

impl FeedError {
    /// What a turn that this ended before its first page says of the gateway.
    #[must_use]
    pub fn connectivity(&self) -> SyncConnectivity {
        match self {
            Self::Client(err) => classify(err),
            Self::NoKey(NoKey::Locked) => SyncConnectivity::NeedsUnlock,
            Self::NoKey(NoKey::Missing) => SyncConnectivity::KeyMissing,
            Self::NoKey(NoKey::Unavailable) => SyncConnectivity::KeyUnavailable,
        }
    }
}

/// The feed a turn reads. The production one wraps the SDK list call; a test
/// supplies a scripted one.
pub trait FeedSource: Send {
    /// Fetch one page of the feed.
    ///
    /// # Errors
    ///
    /// Returns a [`FeedError`], which the turn sorts into a connectivity verdict.
    fn list(&self, input: &RecordsListInput) -> Result<RecordsListResponse, FeedError>;
}

/// The key of a gateway, asked for at every use.
pub type KeySource<'a> = dyn Fn() -> Result<Zeroizing<String>, NoKey> + Send + 'a;

/// The production [`FeedSource`]: a fresh SDK client for each page.
///
/// The SDK client is not `Send` (it boxes a transport that is not), so it cannot be
/// kept across the spawn of the job; building it for each call is what the probe
/// and the balance commands do as well.
///
/// The feed is public and the same for everyone, so it is read without a key: the
/// gateway need not learn which account reads it, and a wrong key does not stop it.
/// Only for a gateway that lets nobody read without one, the key is asked for, at every
/// page, so that none is sent once the vault is locked.
pub struct WorkerFeedSource<'a> {
    base_url: String,
    key: Box<KeySource<'a>>,
    wants_key: Cell<bool>,
}

impl<'a> WorkerFeedSource<'a> {
    /// The feed of the gateway at `base_url`.
    pub fn new(
        base_url: String,
        key: impl Fn() -> Result<Zeroizing<String>, NoKey> + Send + 'a,
    ) -> Self {
        Self {
            base_url,
            key: Box::new(key),
            wants_key: Cell::new(false),
        }
    }

    fn read(
        &self,
        input: &RecordsListInput,
        key: Option<Zeroizing<String>>,
    ) -> Result<RecordsListResponse, ClientError> {
        // The bearer is copied out of the zeroizing buffer only for the one client.
        let key = key.map(|key| key.to_string());
        let client = build_client(&self.base_url, key).map_err(|_| build_failed())?;
        client.records().list(Some(input))
    }
}

impl FeedSource for WorkerFeedSource<'_> {
    fn list(&self, input: &RecordsListInput) -> Result<RecordsListResponse, FeedError> {
        if !self.wants_key.get() {
            let answer = self.read(input, None);
            if !matches!(&answer, Err(ClientError::Http(err)) if err.http_status() == 401) {
                return Ok(answer?);
            }
            self.wants_key.set(true);
        }
        let key = (self.key)().map_err(FeedError::NoKey)?;
        Ok(self.read(input, Some(key))?)
    }
}

/// The error for a client that could not be built (an address that is not one): the
/// same as a gateway that is not there, never a panic.
fn build_failed() -> ClientError {
    ClientError::Outbound(cardanowall::verifier::fetch::OutboundError::Transport {
        url: String::new(),
        message: "sync feed client could not be built".to_string(),
    })
}

/// What a turn came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnOutcome {
    /// Whether the gateway answered to the end and its answers were stored, and if not, why.
    pub connectivity: SyncConnectivity,
    /// The pages read.
    pub pages: u32,
    /// The records that were not here before.
    pub inserted: usize,
    /// The records that are in another block now.
    pub moved: usize,
    /// The records that are gone.
    pub removed: usize,
    /// Whether the gateway knows of another height of the chain than before. How deep
    /// a record lies is counted from there.
    pub tip_moved: bool,
    /// How far the feed is read after the turn.
    pub feed: Feed,
    /// Whether the turn ended only to let others in: there is more to read, and the
    /// next turn can start at once.
    pub more_to_read: bool,
}

impl TurnOutcome {
    /// Whether a list of records that was read before the turn is out of date.
    #[must_use]
    pub fn has_changed_records(&self) -> bool {
        self.inserted > 0 || self.moved > 0 || self.removed > 0 || self.tip_moved
    }
}

/// Why reading stopped before its end.
enum Stop {
    /// The engine is being stopped, or another one is at work already.
    Cancelled,
    /// The turn has read its share.
    Enough,
    /// The gateway did not answer, or not with a page.
    Feed(FeedError),
    /// The gateway's pages do not lead down to the end of the feed.
    Astray,
    /// The disk has no room for what the gateway answered.
    Full,
    /// The database failed.
    Local(anyhow::Error),
}

impl From<anyhow::Error> for Stop {
    fn from(err: anyhow::Error) -> Self {
        Self::Local(err)
    }
}

/// Read the feed of the gateway at `base_url`, for [`PAGES_PER_TURN`] pages at most.
///
/// While a walk down is under way, what came on top since is read first, every
/// [`TOP_INTERVAL`]. Then the walk goes on. When it is at its end, the recheck takes
/// its page, if it is time (`now`, unix seconds).
///
/// Every page is stored together with the position it leads to. So a turn that ends
/// anywhere, by a crash or an error, leaves nothing out: the next one goes on from
/// the last stored page.
///
/// # Errors
///
/// Returns an error only if the local database does not even say what is known of the
/// feed. If it fails later, the outcome is what was stored until then, and the next turn
/// goes on from there. A gateway that does not answer is a
/// [`TurnOutcome::connectivity`].
pub fn run_turn(
    db: &Database,
    base_url: &str,
    network: DeploymentNetwork,
    source: &dyn FeedSource,
    cancel: &CancellationToken,
    now: i64,
) -> anyhow::Result<TurnOutcome> {
    let feed = db.with_tx(|tx| feeds::get_or_create(tx, base_url, network))?;
    let tip = feed.tip_height;
    let mut turn = Turn {
        db,
        source,
        cancel,
        now,
        outcome: TurnOutcome {
            connectivity: SyncConnectivity::Offline,
            pages: 0,
            inserted: 0,
            moved: 0,
            removed: 0,
            tip_moved: false,
            feed,
            more_to_read: false,
        },
    };
    match turn.read() {
        Ok(()) | Err(Stop::Cancelled) => {}
        Err(Stop::Enough) => turn.outcome.more_to_read = true,
        // Also when it gave some pages before. A gateway that never gives the next one would
        // otherwise look like one that was read to the end.
        Err(Stop::Feed(err)) => turn.outcome.connectivity = err.connectivity(),
        // Trying again at once would lead the same way.
        Err(Stop::Astray) => turn.outcome.connectivity = SyncConnectivity::Degraded,
        Err(Stop::Full) => turn.outcome.connectivity = SyncConnectivity::NotStored,
        Err(Stop::Local(err)) => {
            note_failure(db, &err);
            turn.outcome.connectivity = SyncConnectivity::NotStored;
        }
    }
    turn.outcome.tip_moved = turn.outcome.feed.tip_height != tip;
    Ok(turn.outcome)
}

/// Write down that the local database failed. If the records themselves are damaged,
/// they are read anew after the next start.
pub(super) fn note_failure(db: &Database, err: &anyhow::Error) {
    eprintln!("the feed could not be stored: {err}");
    if crate::db::is_damage(err) {
        db.renew_records_at_next_start();
    }
}

/// How many of its newest blocks the chain can replace at most: the security parameter of the
/// protocol, on every network.
const DEEPEST_ROLLBACK: i64 = 2_160;

struct Turn<'a> {
    db: &'a Database,
    source: &'a dyn FeedSource,
    cancel: &'a CancellationToken,
    now: i64,
    outcome: TurnOutcome,
}

impl Turn<'_> {
    fn read(&mut self) -> Result<(), Stop> {
        // A newer version of the app may read what the one before could not.
        records::read_unreadable_again(
            self.db,
            &self.outcome.feed,
            env!("CARGO_PKG_VERSION"),
            |readable| self.outcome.inserted += readable,
        )?;
        let feed = &self.outcome.feed;
        if feed.above.is_some() || has_passed(feed.top_read_at, TOP_INTERVAL, self.now) {
            self.read_above()?;
        }
        self.walk_down()?;
        self.recheck()
    }

    /// Read what came on top since the walk under way began, down to where it began.
    /// The walk then covers that too.
    ///
    /// Where this stops is kept, like the place of the walk itself. So it comes to
    /// its end however much there is, and whatever comes on top of it meanwhile is
    /// for the next time. That is an interval after the end, not after the beginning,
    /// so that the walk itself always gets on in between.
    fn read_above(&mut self) -> Result<(), Stop> {
        while let Some(walk) = self.outcome.feed.walk.clone() {
            let page = self.next_page(self.outcome.feed.above.clone())?;
            let finished = page.joins(walk.from_height);
            let now = self.now;
            self.store(&page, |feed| {
                feed.above.clone_from(&page.rest);
                if finished {
                    feed.above = None;
                    feed.top_read_at = Some(now);
                    // Lower than before if the gateway has lost its newest blocks. They
                    // will come again, and are then read as new.
                    feed.walk = Some(Walk {
                        from_height: page.from_height,
                        ..walk
                    });
                }
            })?;
            if finished {
                break;
            }
        }
        Ok(())
    }

    /// Read from the top, or from where the walk under way stopped, down to what an
    /// earlier walk has read, or to the end of the feed.
    fn walk_down(&mut self) -> Result<(), Stop> {
        loop {
            let begins = self.outcome.feed.walk.is_none();
            let page = self.next_page(self.outcome.feed.walk.clone())?;
            let finished = match self.outcome.feed.read_to_height {
                Some(height) => page.joins(height),
                None => page.rest.is_none(),
            };
            let now = self.now;
            self.store(&page, |feed| {
                if begins {
                    feed.top_read_at = Some(now);
                }
                feed.walk.clone_from(&page.rest);
                if finished {
                    if feed.read_to_height.is_none() {
                        // The first walk has just read all there is.
                        feed.recheck_started_at = Some(now);
                    }
                    // This may be lower than before, as in `read_above`.
                    feed.read_to_height = Some(page.from_height);
                    feed.walk = None;
                }
            })?;
            if finished {
                return Ok(());
            }
        }
    }

    /// The next page of `walk`, or the top one for a walk that is to begin.
    fn next_page(&mut self, walk: Option<Walk>) -> Result<Page, Stop> {
        if self.outcome.pages >= PAGES_PER_TURN {
            return Err(Stop::Enough);
        }
        let page = self.fetch(walk.as_ref());
        if page.as_ref().is_err_and(|stop| ends_a_walk(stop, &walk)) {
            self.save(|feed| {
                feed.walk = None;
                feed.above = None;
            })?;
        }
        page
    }

    /// Read one page of the slow walk over the whole feed, if it is time for one. It
    /// finds what was added below the part that every turn reads, or has gone from there.
    /// This page is beside the share of the turn: a long walk must not hold the recheck up
    /// for good. If the gateway does not give it, the next turn asks again: the feed was
    /// read to its end all the same.
    fn recheck(&mut self) -> Result<(), Stop> {
        let feed = &self.outcome.feed;
        let walk = feed.recheck.clone();
        let is_due = match walk {
            Some(_) => has_passed(feed.recheck_page_at, RECHECK_PAGE_INTERVAL, self.now),
            None => has_passed(feed.recheck_started_at, RECHECK_ROUND_INTERVAL, self.now),
        };
        if !is_due {
            return Ok(());
        }
        let page = match self.fetch(walk.as_ref()) {
            Err(stop) if ends_a_walk(&stop, &walk) => {
                self.save(|feed| feed.recheck = None)?;
                return match stop {
                    Stop::Astray => Err(stop),
                    _ => Ok(()),
                };
            }
            Err(Stop::Feed(_)) => return Ok(()),
            page => page?,
        };
        let now = self.now;
        self.store(&page, |feed| {
            if walk.is_none() {
                feed.recheck_started_at = Some(now);
            }
            feed.recheck_page_at = Some(now);
            feed.recheck.clone_from(&page.rest);
        })
    }

    /// Fetch the page where `walk` stopped, or the top one.
    fn fetch(&mut self, walk: Option<&Walk>) -> Result<Page, Stop> {
        if self.cancel.is_cancelled() {
            return Err(Stop::Cancelled);
        }
        let response = self
            .source
            .list(&RecordsListInput {
                cursor: walk.map(|walk| walk.cursor.clone()),
                limit: Some(SYNC_PAGE_LIMIT),
                // Of every block. Without a range the gateway puts the caller's own
                // publications on top that its index does not have yet, and their
                // blocks are above some that the index is still to bring.
                from_block: Some(0),
                ..RecordsListInput::default()
            })
            .map_err(Stop::Feed)?;
        // The engine may have been stopped while the gateway was answering. The page
        // is then dropped rather than written behind the back of its successor.
        if self.cancel.is_cancelled() {
            return Err(Stop::Cancelled);
        }
        Page::after(walk, response).ok_or(Stop::Astray)
    }

    /// Store a page together with the position it leads to.
    fn store(&mut self, page: &Page, advance: impl FnOnce(&mut Feed)) -> Result<(), Stop> {
        let read = {
            let conn = self.db.get()?;
            let highest = records::highest_block(&conn, self.outcome.feed.id);
            let gone_above = self.gone_above(page, highest.map_err(anyhow::Error::from)?);
            let whole: Vec<_> = [page.whole.clone()].into_iter().chain(gone_above).collect();
            records::read_page(&conn, &page.rows, &whole, &self.outcome.feed)
                .map_err(anyhow::Error::from)?
        };
        // Not stored, it is asked for again: the position stays where it was.
        let weight = read.weight();
        if weight > 0 && !self.db.room().has_for_more(weight) {
            return Err(Stop::Full);
        }
        let stored = self.write(
            |feed, now| {
                feed.synced_at = Some(now);
                if page.tip_height.is_some() {
                    feed.tip_height = page.tip_height;
                }
                advance(feed);
            },
            |tx| records::store_page(tx, &read),
        )?;
        self.outcome.connectivity = SyncConnectivity::Online;
        self.outcome.pages += 1;
        self.outcome.inserted += stored.inserted;
        self.outcome.moved += stored.moved;
        self.outcome.removed += stored.removed;
        Ok(())
    }

    /// The blocks above the highest record of the top page that the chain may have replaced
    /// since they were read. What is stored in one of them is gone, for the gateway has had it
    /// and has it no more. It does not have what is deeper either if it reads the chain anew,
    /// and no rollback takes that away: it will come again. `highest` is the highest block
    /// that a record is stored in.
    fn gone_above(&self, page: &Page, highest: Option<i64>) -> Option<Range<i64>> {
        let (top, now) = (page.top?, page.tip_height?);
        // The gateway may have named a lower one since, as while it reads the chain anew.
        let before = self.outcome.feed.tip_height.max(highest)?;
        // An answer that has not come as far knows less than is known here.
        (now >= before).then(|| top.max(before - DEEPEST_ROLLBACK)..records::MAX_HEIGHT + 1)
    }

    /// Change the position without a page.
    fn save(&mut self, change: impl FnOnce(&mut Feed)) -> Result<(), Stop> {
        self.write(|feed, _now| change(feed), |_tx| Ok(()))
    }

    /// Change the position and store what belongs to the change with it.
    fn write<T>(
        &mut self,
        change: impl FnOnce(&mut Feed, i64),
        store: impl FnOnce(&Transaction<'_>) -> rusqlite::Result<T>,
    ) -> Result<T, Stop> {
        let mut feed = self.outcome.feed.clone();
        change(&mut feed, self.now);
        let stored = self.db.with_tx(|tx| {
            if feeds::advance(tx, &self.outcome.feed, &feed)? {
                store(tx).map(Some)
            } else {
                Ok(None)
            }
        })?;
        let stored = stored.ok_or(Stop::Cancelled)?;
        self.outcome.feed = feed;
        Ok(stored)
    }
}

/// A page of the feed as a turn needs it.
struct Page {
    rows: Vec<records::RecordResource>,
    /// The highest block of the walk so far, this page included.
    from_height: i64,
    /// The blocks that this page has shown whole: everything the gateway has in them is
    /// among its rows. Those at its ends can have more on the pages beside it. And above
    /// the highest record there may be blocks that the gateway has yet to read.
    whole: Range<i64>,
    /// On the top page, the block from which on the gateway has nothing that is not among its
    /// rows.
    top: Option<i64>,
    /// What is left of the walk after this page, or `None` at the end of the feed.
    rest: Option<Walk>,
    tip_height: Option<i64>,
}

impl Page {
    /// The answer to a question for the page where `walk` stopped, or for the top one.
    ///
    /// `None` if this way there may be no end: the page is not below the ones before
    /// it, or the gateway does not say where the next one is. An answer that is
    /// repeated would otherwise be read forever, and one without a next page would
    /// pass for the end of the feed.
    fn after(walk: Option<&Walk>, response: RecordsListResponse) -> Option<Self> {
        let heights: Vec<i64> = response
            .data
            .iter()
            .filter_map(records::height_of)
            .collect();
        let seen_to = walk.map_or(records::MAX_HEIGHT, |walk| walk.at_height);
        let goes_down = heights.is_sorted_by(|above, below| above >= below)
            && heights.first().is_none_or(|first| *first <= seen_to);
        let at_height = heights.last().copied().unwrap_or(seen_to);
        let rows_there = if at_height < seen_to {
            heights
                .iter()
                .filter(|height| **height == at_height)
                .count()
        } else {
            // A page without a single record counts too.
            response.data.len().max(1)
        };
        let rows_there = i64::try_from(rows_there).ok()?
            + walk
                .filter(|walk| walk.at_height == at_height)
                .map_or(0, |walk| walk.rows_there);
        let from_height = match walk {
            Some(walk) if walk.at_height < records::MAX_HEIGHT => walk.from_height,
            _ => heights.first().copied().unwrap_or(0),
        };
        let rest = if response.has_more {
            Some(Walk {
                from_height,
                cursor: response.next_cursor?,
                at_height,
                rows_there,
            })
        } else {
            None
        };
        let whole_from = match rest {
            Some(_) => at_height.saturating_add(1),
            None => 0,
        };
        let whole_to = match walk {
            Some(walk) => walk.at_height,
            None => heights.first().copied().unwrap_or(0),
        };
        let leads_on = rest.is_none() || rows_there <= MAX_ROWS_OF_ONE_BLOCK;
        (goes_down && leads_on).then_some(Self {
            from_height,
            whole: whole_from..whole_to,
            top: walk.is_none().then_some(whole_from.max(whole_to)),
            rest,
            tip_height: response.tip_block_height.and_then(records::height),
            rows: response.data,
        })
    }

    /// Whether a walk down to `height`, up to which everything was read before, can end
    /// with this page. It goes further by as many blocks as the chain can still replace,
    /// for they may have been others when they were read.
    fn joins(&self, height: i64) -> bool {
        self.rest
            .as_ref()
            .is_none_or(|rest| rest.at_height < height.saturating_sub_unsigned(FINAL_DEPTH))
    }
}

/// Whether `stop` says that `walk` leads no further: the gateway no longer takes a
/// cursor it gave, because it was replaced or updated or the cursor is too old, or
/// its pages go astray. The walk then starts over; what is known costs little.
fn ends_a_walk(stop: &Stop, walk: &Option<Walk>) -> bool {
    match stop {
        Stop::Feed(FeedError::Client(err)) => walk.is_some() && refuses_the_request(err),
        Stop::Astray => true,
        _ => false,
    }
}

/// Whether the gateway answered that the request itself is wrong.
fn refuses_the_request(err: &ClientError) -> bool {
    matches!(err, ClientError::Http(http) if matches!(http.problem.status, 400 | 404 | 410 | 422))
}

/// Whether `interval` seconds have passed since `last`. A time in the future says
/// that the clock was set back, and that it is not known.
fn has_passed(last: Option<i64>, interval: i64, now: i64) -> bool {
    last.is_none_or(|last| last > now || now - last >= interval)
}
