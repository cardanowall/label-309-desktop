//! Holding a record of Sent against the chain: whether its transaction has the bytes that
//! were published from this device.

use cardanowall::verifier::fetch::FetchTransport;

use crate::chain::{Carries, OnChain, FINAL_DEPTH};
use crate::clock::now_unix;
use crate::db::models::SentRow;
use crate::db::sent;
use crate::db::{with_busy_retry, Database};
use crate::ipc::error::{IpcError, IpcErrorCode};

/// A record whose transaction was read from the chain.
#[derive(Debug)]
pub struct Compared {
    /// The record as it was when the explorer was asked.
    pub row: SentRow,
    /// Its transaction.
    pub chain: OnChain,
    /// Whether it has the bytes that were published. If so, it is deep enough to be final.
    pub is_same: bool,
}

/// Read the transaction of the record `poe_id` from a public explorer, through `transport`,
/// and write down whether it has the bytes that were published from here.
///
/// Other bytes are other bytes at any depth, for the hash of the transaction fixes them. The
/// same ones say nothing for good until the transaction is final, so nothing is written
/// down before.
///
/// # Errors
///
/// [`IpcErrorCode::NotConfirmedYet`] while the record is in no transaction, or in one that is
/// not final or that it has left meanwhile, [`IpcErrorCode::NoLocalBytes`] when this device
/// does not have what was published, [`IpcErrorCode::InvalidParams`] when there is no such
/// record, and the errors of [`chain::read`](crate::chain::read).
pub fn compare(
    db: &Database,
    transport: &dyn FetchTransport,
    poe_id: &str,
    is_cancelled: &dyn Fn() -> bool,
) -> Result<Compared, IpcError> {
    let internal = |_| IpcError::internal();
    // No connection is held while the explorer is asked.
    let conn = db.get().map_err(|_| IpcError::internal())?;
    let row = sent::get(&conn, poe_id).map_err(internal)?;
    drop(conn);
    let row = row.ok_or_else(|| {
        IpcError::new(
            IpcErrorCode::InvalidParams,
            "There is no such record in Sent.",
        )
    })?;
    let Some(tx_hash) = row.tx_hash.as_deref() else {
        return Err(not_final());
    };
    let Some(published) = row.record_cbor.as_deref() else {
        return Err(IpcError::new(
            IpcErrorCode::NoLocalBytes,
            "This device does not have the bytes of the record.",
        ));
    };

    let chain = crate::chain::read(transport, tx_hash, row.network, is_cancelled)?;
    let mismatch = match &chain.carries {
        Carries::Bytes(bytes) if bytes == published => None,
        Carries::Bytes(_) => Some("other-record"),
        Carries::Nothing => Some("no-record"),
        Carries::Malformed => Some("malformed-metadata"),
    };
    if mismatch.is_none() && chain.depth < FINAL_DEPTH {
        return Err(not_final());
    }
    let conn = db.get().map_err(|_| IpcError::internal())?;
    let is_written = with_busy_retry(|| sent::set_compared(&conn, &row, mismatch, now_unix()));
    // The gateway has put the record into another transaction while the explorer was asked
    // about the first.
    if !is_written.map_err(internal)? {
        return Err(not_final());
    }
    Ok(Compared {
        row,
        chain,
        is_same: mismatch.is_none(),
    })
}

fn not_final() -> IpcError {
    IpcError::new(
        IpcErrorCode::NotConfirmedYet,
        "The record is not deep enough on the chain yet.",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::{database, sent as row, Chain};
    use cardanowall::verifier::fetch::{OutboundError, TransportAnswer, TransportRequest};

    const PUBLISHED: &[u8] = b"what was published";

    /// A database whose Sent has the record "p", published as [`PUBLISHED`], in `tx_hash`.
    fn sent_in(tx_hash: Option<&str>) -> (tempfile::TempDir, Database) {
        let (dir, db) = database();
        let mut row = row("p", "confirmed");
        row.tx_hash = tx_hash.map(str::to_string);
        row.record_cbor = Some(PUBLISHED.to_vec());
        sent::insert(&db.get().unwrap(), &row).unwrap();
        (dir, db)
    }

    fn written(db: &Database) -> Option<bool> {
        let row = sent::get(&db.get().unwrap(), "p").unwrap().unwrap();
        row.chain_verified
    }

    #[test]
    fn the_bytes_of_the_transaction_decide() {
        for (carried, depth, is_same) in [
            (PUBLISHED, FINAL_DEPTH, true),
            // The transaction can never have what was published.
            (b"something else", FINAL_DEPTH, false),
            (b"something else", 1, false),
        ] {
            let chain = Chain::with(carried, depth);
            let (_dir, db) = sent_in(Some(&chain.tx_hash));
            let compared = compare(&db, &chain, "p", &|| false).unwrap();
            assert_eq!(compared.is_same, is_same);
            assert_eq!(compared.chain.depth, depth);
            assert_eq!(written(&db), Some(is_same));
        }
        let chain = Chain::with_metadata(vec![], FINAL_DEPTH);
        let (_dir, db) = sent_in(Some(&chain.tx_hash));
        assert!(!compare(&db, &chain, "p", &|| false).unwrap().is_same);
        assert_eq!(written(&db), Some(false));
    }

    #[test]
    fn nothing_is_said_of_a_record_whose_transaction_can_still_go_away() {
        let chain = Chain::with(PUBLISHED, FINAL_DEPTH - 1);
        for tx_hash in [Some(chain.tx_hash.as_str()), None] {
            let (_dir, db) = sent_in(tx_hash);
            let error = compare(&db, &chain, "p", &|| false).unwrap_err();
            assert_eq!(error.code, IpcErrorCode::NotConfirmedYet);
            assert_eq!(written(&db), None);
        }
    }

    /// The chain, while whose explorer is asked the gateway moves the record elsewhere.
    struct Meanwhile<'a>(&'a Chain, &'a Database);

    impl FetchTransport for Meanwhile<'_> {
        fn fetch(
            &self,
            url: &str,
            request: &TransportRequest<'_>,
        ) -> Result<TransportAnswer, OutboundError> {
            let conn = self.1.get().unwrap();
            conn.execute("UPDATE sent SET tx_hash = 'another'", [])
                .unwrap();
            self.0.fetch(url, request)
        }
    }

    #[test]
    fn what_was_found_of_one_transaction_is_not_written_down_for_the_next() {
        let chain = Chain::with(PUBLISHED, FINAL_DEPTH);
        let (_dir, db) = sent_in(Some(&chain.tx_hash));
        let error = compare(&db, &Meanwhile(&chain, &db), "p", &|| false).unwrap_err();
        assert_eq!(error.code, IpcErrorCode::NotConfirmedYet);
        assert_eq!(written(&db), None);
    }

    #[test]
    fn without_the_published_bytes_there_is_nothing_to_compare() {
        let chain = Chain::with(PUBLISHED, FINAL_DEPTH);
        let (_dir, db) = sent_in(Some(&chain.tx_hash));
        let conn = db.get().unwrap();
        conn.execute("UPDATE sent SET record_cbor = NULL", [])
            .unwrap();
        let code = |poe_id: &str| compare(&db, &chain, poe_id, &|| false).unwrap_err().code;
        assert_eq!(code("p"), IpcErrorCode::NoLocalBytes);
        assert_eq!(code("of nobody"), IpcErrorCode::InvalidParams);
    }
}
