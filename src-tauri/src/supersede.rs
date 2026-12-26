//! Which records replace which: one step back and one step forward from a record.
//!
//! A record may say that it replaces an earlier one (`supersedes`). Anyone can say
//! so about any record, so a link comes with the signers that both records have.
//! These are the ones whose signatures this app checked itself when it took the
//! record in, never what a gateway says about it. A record without a valid
//! signature has none.
//!
//! A shared signer says that the claim is by one who signed the other record as
//! well. When a record has several signers, each of them may name a successor of
//! its own, and nothing here says which one counts. The claim says nothing about
//! which of the two came first or how final either of them is, and it revokes
//! nothing: the replaced record stays valid. Only records on this device are known
//! here, so one that replaces this and was not read yet is missing.

use crate::db::feeds::Shown;
use crate::db::models::DbRecord;
use crate::db::records;

/// A record in the graph, or the hash of one that is not here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SupersedeNode {
    /// The transaction hash.
    pub tx_hash: String,
    /// The record, if this device has it.
    pub record: Option<DbRecord>,
    /// The keys (hex) that signed both it and the record the graph is about, in its own
    /// order. None for that record itself.
    pub shared_signers: Vec<String>,
}

/// A record with its nearest neighbours.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SupersedeGraph {
    /// The record the graph is about.
    pub center: SupersedeNode,
    /// The one it says it replaces, whether it is here or not.
    pub predecessor: Option<SupersedeNode>,
    /// Those that say they replace it: first those with a shared signer, then the newer.
    pub successors: Vec<SupersedeNode>,
    /// Whether there are more of them than `successors` has.
    pub more_successors: bool,
}

/// The most records that are shown as replacing one. Anyone may publish any number
/// of them, and those with a shared signer come first.
pub const MAX_SUCCESSORS: usize = 20;

/// Build the graph around the record in `tx_hash`.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn build_graph(
    conn: &rusqlite::Connection,
    shown: Shown,
    tx_hash: &str,
) -> rusqlite::Result<SupersedeGraph> {
    let tx_hash = tx_hash.trim().to_ascii_lowercase();
    let center = records::get(conn, shown, &tx_hash)?;

    let mut predecessor = None;
    if let Some((later, earlier)) = center
        .as_ref()
        .and_then(|record| Some((record, record.supersedes_tx.as_ref()?)))
    {
        let record = records::get(conn, shown, earlier)?;
        predecessor = Some(SupersedeNode {
            tx_hash: earlier.clone(),
            shared_signers: match &record {
                Some(earlier) => {
                    records::shared_signers(conn, earlier.mirror_seq, later.mirror_seq)?
                }
                None => Vec::new(),
            },
            record,
        });
    }

    // One more than is shown, to know whether there are more.
    let mut successors = records::successors(conn, shown, &tx_hash, MAX_SUCCESSORS as i64 + 1)?;
    let more_successors = successors.len() > MAX_SUCCESSORS;
    successors.truncate(MAX_SUCCESSORS);

    let successors = successors.into_iter().map(|record| {
        let shared_signers = match &center {
            Some(center) => records::shared_signers(conn, record.mirror_seq, center.mirror_seq)?,
            None => Vec::new(),
        };
        Ok(SupersedeNode {
            tx_hash: record.tx_hash.clone(),
            record: Some(record),
            shared_signers,
        })
    });
    let successors = successors.collect::<rusqlite::Result<_>>()?;

    Ok(SupersedeGraph {
        center: SupersedeNode {
            tx_hash,
            record: center,
            shared_signers: Vec::new(),
        },
        predecessor,
        successors,
        more_successors,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::{database, shown, take, tx, Fixture};

    #[test]
    fn a_link_comes_with_the_signers_that_both_records_have() {
        let (_dir, db) = database();
        let reply = |n: u32, seeds: &[u8]| {
            seeds
                .iter()
                .fold(
                    Fixture::open(&n.to_be_bytes()).replacing(&tx(1)),
                    |record, seed| record.signed_by([*seed; 32]),
                )
                .row(&tx(n), n.into())
        };
        take(
            &db,
            &[
                Fixture::open(b"first")
                    .signed_by([1; 32])
                    .signed_by([2; 32])
                    .row(&tx(1), 1),
                reply(2, &[1]),
                // By the second signer, and not as the first.
                reply(3, &[3, 2]),
                reply(4, &[3]),
                reply(5, &[]),
            ],
        );
        let conn = db.get().unwrap();
        let key = |seed: u8| {
            let pair = cardanowall::seed_derive::derive_ed25519_keypair(&[seed; 32]).unwrap();
            cardanowall::hex::encode(&pair.public_key)
        };
        let graph = build_graph(&conn, shown(&conn), &tx(1)).unwrap();
        assert_eq!(graph.predecessor, None);
        assert!(!graph.more_successors);
        let successors: Vec<_> = graph
            .successors
            .iter()
            .map(|node| (node.tx_hash.clone(), node.shared_signers.clone()))
            .collect();
        assert_eq!(
            successors,
            [
                (tx(3), vec![key(2)]),
                (tx(2), vec![key(1)]),
                (tx(5), vec![]),
                (tx(4), vec![])
            ]
        );
        for (n, signers) in [(3, vec![key(2)]), (4, vec![]), (5, vec![])] {
            let earlier = build_graph(&conn, shown(&conn), &tx(n))
                .unwrap()
                .predecessor
                .unwrap();
            assert_eq!((earlier.tx_hash, earlier.shared_signers), (tx(1), signers));
        }
    }

    #[test]
    fn two_unsigned_records_are_not_by_the_same_author() {
        let (_dir, db) = database();
        take(
            &db,
            &[
                Fixture::open(b"a").row(&tx(1), 1),
                Fixture::open(b"b").replacing(&tx(1)).row(&tx(2), 2),
            ],
        );
        let conn = db.get().unwrap();
        let graph = build_graph(&conn, shown(&conn), &tx(1)).unwrap();
        assert!(graph.successors[0].shared_signers.is_empty());
    }

    #[test]
    fn a_flood_of_strangers_neither_fills_the_list_nor_hides_the_author() {
        let (_dir, db) = database();
        let mut rows = vec![
            Fixture::open(b"first").signed_by([1; 32]).row(&tx(1), 1),
            Fixture::open(b"second")
                .replacing(&tx(1))
                .signed_by([1; 32])
                .row(&tx(2), 2),
        ];
        rows.extend((0..MAX_SUCCESSORS as u32 + 10).map(|n| {
            Fixture::open(&n.to_be_bytes())
                .replacing(&tx(1))
                .row(&tx(100 + n), u64::from(100 + n))
        }));
        take(&db, &rows);
        let conn = db.get().unwrap();
        let graph = build_graph(&conn, shown(&conn), &tx(1)).unwrap();
        assert_eq!(graph.successors.len(), MAX_SUCCESSORS);
        assert!(graph.more_successors);
        assert_eq!(graph.successors[0].tx_hash, tx(2));
        assert_eq!(graph.successors[0].shared_signers.len(), 1);
    }

    #[test]
    fn what_is_not_here_is_named_without_a_record() {
        let (_dir, db) = database();
        take(&db, &[Fixture::open(b"b").replacing(&tx(1)).row(&tx(2), 2)]);
        let conn = db.get().unwrap();
        let earlier = build_graph(&conn, shown(&conn), &tx(2))
            .unwrap()
            .predecessor
            .unwrap();
        assert_eq!((earlier.tx_hash, earlier.record), (tx(1), None));
        // Those that replace it are known even so.
        let unknown = build_graph(&conn, shown(&conn), &tx(1).to_uppercase()).unwrap();
        assert_eq!(unknown.center.record, None);
        assert_eq!(unknown.successors[0].tx_hash, tx(2));
    }
}
