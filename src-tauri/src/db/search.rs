//! Finding records by what they are about: a content hash, or a file.

use rusqlite::{Connection, ToSql};

use super::feeds::Shown;
use super::models::DbRecord;
use super::records;

/// The most records a search returns, so that a broad prefix cannot fill the
/// memory.
pub const MAX_SEARCH_RESULTS: i64 = 200;

/// The records with the content hash `digest_hex`, by any algorithm.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn by_hash(
    conn: &Connection,
    shown: Shown,
    digest_hex: &str,
) -> rusqlite::Result<Vec<DbRecord>> {
    let digest = digest_hex.to_ascii_lowercase();
    find(conn, shown, "digest_hex = ?3", &[&digest])
}

/// The records with a content hash that begins with `prefix`.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn by_hash_prefix(
    conn: &Connection,
    shown: Shown,
    prefix: &str,
) -> rusqlite::Result<Vec<DbRecord>> {
    let from = prefix.to_ascii_lowercase();
    // "g" is the first character after every hex digit. A range is read from the
    // index whatever the collation is, and LIKE is not.
    let to = format!("{from}g");
    find(
        conn,
        shown,
        "digest_hex >= ?3 AND digest_hex < ?4",
        &[&from, &to],
    )
}

/// The records of the file whose digests these are: one of their contents has a digest of
/// it, and none that is another file's. Each digest is looked for under its own algorithm:
/// both have 32 bytes, so nothing else tells them apart.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn by_file(
    conn: &Connection,
    shown: Shown,
    sha2_256_hex: &str,
    blake2b_256_hex: &str,
) -> rusqlite::Result<Vec<DbRecord>> {
    find(
        conn,
        shown,
        "(digest_hex, alg) IN (VALUES (?3, 'sha2-256'), (?4, 'blake2b-256')) \
         AND NOT EXISTS ( \
           SELECT 1 FROM record_hash other \
           WHERE other.mirror_seq = record_hash.mirror_seq \
             AND other.item_idx = record_hash.item_idx \
             AND ((other.alg = 'sha2-256' AND other.digest_hex <> ?3) \
               OR (other.alg = 'blake2b-256' AND other.digest_hex <> ?4)))",
        &[
            &sha2_256_hex.to_ascii_lowercase(),
            &blake2b_256_hex.to_ascii_lowercase(),
        ],
    )
}

/// The records with a row in `record_hash` that meets `condition`, once each, the
/// newest block first.
fn find(
    conn: &Connection,
    shown: Shown,
    condition: &str,
    values: &[&dyn ToSql],
) -> rusqlite::Result<Vec<DbRecord>> {
    let mut binds: Vec<&dyn ToSql> = vec![&shown.feed_id, &MAX_SEARCH_RESULTS];
    binds.extend(values);
    let mut stmt = conn.prepare(&format!(
        "SELECT {} FROM record r \
         WHERE r.mirror_seq IN (SELECT mirror_seq FROM record_hash WHERE {condition}) \
           AND r.feed_id = ?1 \
         ORDER BY r.block_time DESC, r.mirror_seq DESC LIMIT ?2",
        records::SELECT_COLS
    ))?;
    let rows = stmt.query_map(&*binds, records::row_to_record)?;
    rows.collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::{database, shown, shown_from, take, tx, Fixture};
    use crate::network::DeploymentNetwork;
    use cardanowall::hash::{blake2b256, sha256};
    use cardanowall::hex::encode;

    fn hashes(found: rusqlite::Result<Vec<DbRecord>>) -> Vec<String> {
        found.unwrap().into_iter().map(|r| r.tx_hash).collect()
    }

    #[test]
    fn a_record_is_found_by_a_hash_a_prefix_or_the_file_once() {
        let (_dir, db) = database();
        take(
            &db,
            &[
                Fixture::open(b"letter").row(&tx(1), 1),
                // The same content twice in one record.
                Fixture::open(b"letter")
                    .and(Fixture::open(b"letter"))
                    .row(&tx(2), 2),
                Fixture::open(b"other").row(&tx(3), 3),
            ],
        );
        let conn = db.get().unwrap();
        let (sha, blake) = (encode(&sha256(b"letter")), encode(&blake2b256(b"letter")));
        let expected = [tx(2), tx(1)];
        for digest in [&sha, &blake, &sha.to_uppercase()] {
            assert_eq!(hashes(by_hash(&conn, shown(&conn), digest)), expected);
            assert_eq!(
                hashes(by_hash_prefix(&conn, shown(&conn), &digest[..12])),
                expected
            );
        }
        assert_eq!(hashes(by_file(&conn, shown(&conn), &sha, &blake)), expected);
        assert!(hashes(by_hash(&conn, shown(&conn), &sha[..12])).is_empty());
        let elsewhere = shown_from(&conn, "https://other.example", DeploymentNetwork::Mainnet);
        assert!(hashes(by_hash(&conn, elsewhere, &sha)).is_empty());
    }

    #[test]
    fn a_file_is_not_found_by_a_digest_of_the_other_algorithm() {
        let (_dir, db) = database();
        take(&db, &[Fixture::open(b"letter").row(&tx(1), 1)]);
        let conn = db.get().unwrap();
        let (sha, blake) = (encode(&sha256(b"letter")), encode(&blake2b256(b"letter")));
        assert!(hashes(by_file(&conn, shown(&conn), &blake, &sha)).is_empty());
    }

    #[test]
    fn a_file_is_not_found_by_a_content_that_has_another_files_digest_too() {
        let (_dir, db) = database();
        let with = |alg: &str, digest: Vec<u8>| {
            let mut record = Fixture::open(b"letter");
            let items = record.0.items.as_mut().unwrap();
            items[0].hashes.retain(|(known, _)| known != alg);
            items[0].hashes.push((alg.to_string(), digest));
            record
        };
        take(
            &db,
            &[
                with("blake2b-256", blake2b256(b"other").to_vec()).row(&tx(1), 1),
                with("sha2-256", sha256(b"other").to_vec()).row(&tx(2), 2),
                // The other content of the record is the file.
                with("sha2-256", sha256(b"other").to_vec())
                    .and(Fixture::open(b"letter"))
                    .row(&tx(3), 3),
            ],
        );
        let conn = db.get().unwrap();
        let (sha, blake) = (encode(&sha256(b"letter")), encode(&blake2b256(b"letter")));
        assert_eq!(hashes(by_file(&conn, shown(&conn), &sha, &blake)), [tx(3)]);
    }

    #[test]
    fn a_prefix_that_fits_everything_does_not_return_everything() {
        let (_dir, db) = database();
        let total = MAX_SEARCH_RESULTS as u32 + 5;
        let rows: Vec<_> = (0..total)
            .map(|n| Fixture::open(b"same").row(&tx(n), n.into()))
            .collect();
        take(&db, &rows);
        let conn = db.get().unwrap();
        let found = hashes(by_hash_prefix(&conn, shown(&conn), ""));
        assert_eq!(found.len(), MAX_SEARCH_RESULTS as usize);
        assert_eq!(found[0], tx(total - 1));
    }
}
