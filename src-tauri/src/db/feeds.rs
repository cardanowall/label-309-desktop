//! How far each gateway's feed has been read.
//!
//! A feed runs from the newest block down, and is read in walks: from the top down
//! to where the last finished walk began. A walk that is interrupted goes on from
//! where it stopped, and only a finished one moves `read_to_height`, so nothing is
//! left between two walks. What comes on top while one is under way is read by a
//! second walk above it, down to where the first began. Beside that runs a slow
//! recheck of the whole feed, which brings in what a gateway added far below the top.
//!
//! A gateway is known here by its address and its chain, not by the connection the
//! user has set up: under a new address there may be another gateway, with another
//! feed, and what was read of the first says nothing about it. The lists show the
//! records of one feed, the active gateway's.

use rusqlite::{params, Connection, OptionalExtension, Transaction};

use super::{records, Database};
use crate::network::DeploymentNetwork;

/// Whose records are shown: those of the active gateway's feed, and what the user
/// published themselves on its chain.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Shown {
    /// The chain; `None` when there is no gateway, or it has not said which one it
    /// serves. Then what the user published themselves is shown of every chain.
    pub network: Option<DeploymentNetwork>,
    /// The feed; `None` when there is no gateway, or nothing was read from it yet.
    /// Then there are no records.
    pub feed_id: Option<i64>,
}

/// What is known of one gateway's feed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Feed {
    /// The row id.
    pub id: i64,
    /// The chain the gateway serves.
    pub network: DeploymentNetwork,
    /// The highest block the gateway has reported.
    pub tip_height: Option<i64>,
    /// When a page was last read (unix seconds).
    pub synced_at: Option<i64>,
    /// Every block up to this one has been read; `None` until the first walk is
    /// finished.
    pub read_to_height: Option<i64>,
    /// When the walk under way began, or was last joined by the one above it (unix
    /// seconds).
    pub top_read_at: Option<i64>,
    /// The walk under way.
    pub walk: Option<Walk>,
    /// The walk over what came on top since [`Feed::walk`] began, down to where it
    /// began. There is none without that one.
    pub above: Option<Walk>,
    /// The recheck, while one is under way.
    pub recheck: Option<Walk>,
    /// When the last recheck began (unix seconds).
    pub recheck_started_at: Option<i64>,
    /// When the recheck last read a page (unix seconds).
    pub recheck_page_at: Option<i64>,
}

impl Feed {
    /// What the lists show while this is the active gateway's feed.
    #[must_use]
    pub fn shown(&self) -> Shown {
        Shown {
            network: Some(self.network),
            feed_id: Some(self.id),
        }
    }
}

/// A walk that has not reached its end.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Walk {
    /// The highest block of the feed when the walk began. When it ends, everything
    /// up to here has been read.
    pub from_height: i64,
    /// The gateway's cursor for the next page.
    pub cursor: String,
    /// The lowest block it has seen: the next page is in it or below it.
    pub at_height: i64,
    /// How many rows it has read in that block.
    pub rows_there: i64,
}

/// What is known of the feed at `base_url`, or `None` if it was never read.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn get(
    conn: &Connection,
    base_url: &str,
    network: DeploymentNetwork,
) -> rusqlite::Result<Option<Feed>> {
    let id = conn
        .query_row(
            "SELECT id FROM feed WHERE base_url = ?1 AND network = ?2",
            params![base_url, network],
            |row| row.get(0),
        )
        .optional()?;
    match id {
        Some(id) => by_id(conn, id),
        None => Ok(None),
    }
}

fn by_id(conn: &Connection, id: i64) -> rusqlite::Result<Option<Feed>> {
    let feed = conn
        .query_row(
            "SELECT network, tip_height, synced_at, read_to_height, top_read_at, \
               recheck_started_at, recheck_page_at \
             FROM feed WHERE id = ?1",
            params![id],
            |row| {
                Ok(Feed {
                    id,
                    network: row.get(0)?,
                    tip_height: row.get(1)?,
                    synced_at: row.get(2)?,
                    read_to_height: row.get(3)?,
                    top_read_at: row.get(4)?,
                    recheck_started_at: row.get(5)?,
                    recheck_page_at: row.get(6)?,
                    ..Feed::default()
                })
            },
        )
        .optional()?;
    let Some(mut feed) = feed else {
        return Ok(None);
    };
    for (part, walk) in parts(&mut feed) {
        *walk = conn
            .query_row(
                "SELECT from_height, cursor, at_height, rows_there \
                 FROM feed_walk WHERE feed_id = ?1 AND part = ?2",
                params![id, part],
                |row| {
                    Ok(Walk {
                        from_height: row.get(0)?,
                        cursor: row.get(1)?,
                        at_height: row.get(2)?,
                        rows_there: row.get(3)?,
                    })
                },
            )
            .optional()?;
    }
    Ok(Some(feed))
}

/// The walks of `feed`, by their names in the database.
fn parts(feed: &mut Feed) -> [(&'static str, &mut Option<Walk>); 3] {
    [
        ("down", &mut feed.walk),
        ("above", &mut feed.above),
        ("recheck", &mut feed.recheck),
    ]
}

/// What is known of the feed at `base_url`, which may be nothing yet.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn get_or_create(
    tx: &Transaction<'_>,
    base_url: &str,
    network: DeploymentNetwork,
) -> rusqlite::Result<Feed> {
    tx.execute(
        "INSERT INTO feed (base_url, network) VALUES (?1, ?2) \
         ON CONFLICT(base_url, network) DO NOTHING",
        params![base_url, network],
    )?;
    get(tx, base_url, network)?.ok_or(rusqlite::Error::QueryReturnedNoRows)
}

/// Write how far a feed has been read: `to`, for who left it at `from`.
///
/// Returns whether it was written. It is not if the feed is not at `from` any more:
/// a reader that was told to stop can still be here when the next one is at work, and
/// must not take it back to its own place.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn advance(tx: &Transaction<'_>, from: &Feed, to: &Feed) -> rusqlite::Result<bool> {
    if by_id(tx, from.id)?.as_ref() != Some(from) {
        return Ok(false);
    }
    tx.execute(
        "UPDATE feed SET tip_height = ?2, synced_at = ?3, read_to_height = ?4, \
           top_read_at = ?5, recheck_started_at = ?6, recheck_page_at = ?7 \
         WHERE id = ?1",
        params![
            to.id,
            to.tip_height,
            to.synced_at,
            to.read_to_height,
            to.top_read_at,
            to.recheck_started_at,
            to.recheck_page_at,
        ],
    )?;
    for (part, walk) in parts(&mut to.clone()) {
        match walk {
            Some(walk) => tx.execute(
                "INSERT INTO feed_walk \
                   (feed_id, part, from_height, cursor, at_height, rows_there) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6) \
                 ON CONFLICT(feed_id, part) DO UPDATE SET \
                   from_height = excluded.from_height, cursor = excluded.cursor, \
                   at_height = excluded.at_height, rows_there = excluded.rows_there",
                params![
                    to.id,
                    part,
                    walk.from_height,
                    walk.cursor,
                    walk.at_height,
                    walk.rows_there
                ],
            )?,
            None => tx.execute(
                "DELETE FROM feed_walk WHERE feed_id = ?1 AND part = ?2",
                params![to.id, part],
            )?,
        };
    }
    Ok(true)
}

/// How many records are removed in one transaction. Nobody else can write until it ends.
const REMOVED_AT_ONCE: usize = 200;

/// Forget every gateway that no connection leads to any more, with the records that
/// were read from it. If the user connects to it again, they are read again.
///
/// # Errors
///
/// Returns the first database error. What was removed until then stays removed, and the
/// next time goes on with the rest.
pub fn forget_unused(db: &Database) -> anyhow::Result<()> {
    while forget_some(db, REMOVED_AT_ONCE)? {}
    Ok(())
}

/// Remove up to `limit` records of a gateway that no connection leads to, and with its last
/// ones the gateway. Returns whether there may be more to remove.
///
/// The gateway is looked for anew every time, where nobody else can write: the user may be
/// connecting to it again. How far it was read is forgotten first, so that it is then read
/// from its top, and what was removed of it is found.
pub(super) fn forget_some(db: &Database, limit: usize) -> anyhow::Result<bool> {
    let unused = "SELECT id FROM feed \
                  WHERE base_url NOT IN (SELECT base_url FROM provider) LIMIT 1";
    db.with_tx(|tx| {
        let feed_id: Option<i64> = tx.query_row(unused, [], |row| row.get(0)).optional()?;
        let Some(feed_id) = feed_id else {
            return Ok(false);
        };
        tx.execute("DELETE FROM feed_walk WHERE feed_id = ?1", params![feed_id])?;
        if records::remove_some(tx, feed_id, limit)? {
            tx.execute("DELETE FROM feed WHERE id = ?1", params![feed_id])?;
        } else {
            tx.execute(
                "UPDATE feed SET tip_height = NULL, synced_at = NULL, read_to_height = NULL, \
                   top_read_at = NULL, recheck_started_at = NULL, recheck_page_at = NULL \
                 WHERE id = ?1",
                params![feed_id],
            )?;
        }
        Ok(true)
    })
}
