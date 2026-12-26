-- The database of the public records, and of what is worked out from them.
--
-- All of it can be read from a gateway and worked out again. So it has no
-- migrations: a file with another version of this schema, or a damaged one, is
-- replaced by an empty one.

-- One gateway's feed, and how far it has been read. The feed runs from the newest
-- block down. A gateway is its address and its chain: under another address it is
-- another gateway, with another feed. The number of a feed that was forgotten is not
-- given out again: a reader of the old one could otherwise write into the new one.
CREATE TABLE feed (
  id                 INTEGER PRIMARY KEY AUTOINCREMENT,
  base_url           TEXT NOT NULL,
  network            TEXT NOT NULL,
  tip_height         INTEGER,
  synced_at          INTEGER,
  -- Every block up to this one has been read. NULL until the first walk is done.
  read_to_height     INTEGER,
  -- When the walk down began, or what had come on top since was last read to its end.
  top_read_at        INTEGER,
  recheck_started_at INTEGER,
  recheck_page_at    INTEGER,
  -- The version of the app that last tried what could not be read of this feed.
  tried_by_version   TEXT,
  UNIQUE (base_url, network)
) STRICT;

-- A walk over a feed that has not reached its end. "down" goes from the top to
-- read_to_height, "above" over what came on top since that one began, and "recheck"
-- slowly over all of it once more, for what was added below.
CREATE TABLE feed_walk (
  feed_id     INTEGER NOT NULL REFERENCES feed(id),
  part        TEXT NOT NULL CHECK (part IN ('down', 'above', 'recheck')),
  -- The highest block it has seen.
  from_height INTEGER NOT NULL,
  -- The gateway's cursor for the next page.
  cursor      TEXT NOT NULL,
  -- The lowest block it has seen, and how many rows it has read in it.
  at_height   INTEGER NOT NULL,
  rows_there  INTEGER NOT NULL,
  PRIMARY KEY (feed_id, part)
) STRICT, WITHOUT ROWID;

-- One record of one feed. What it says about itself (kinds, counts, kem) is worked
-- out here from its bytes; a gateway's word is taken for which transaction it is in,
-- and for where that is in the chain. Nothing here can check that word, so each
-- gateway's is kept apart: what one says never stands in for what another says.
-- digest is the SHA-256 of its bytes: with the transaction it says whether two
-- gateways serve the same record. mirror_seq grows in the order in which records
-- arrive, and is how far an identity has tried to open them. kinds has a bit for every
-- way in which a file of it can be read: 1 by everyone, 2 by recipients, 4 with a
-- passphrase, 8 in a way that was not known when it was stored.
CREATE TABLE record (
  mirror_seq    INTEGER PRIMARY KEY AUTOINCREMENT,
  feed_id       INTEGER NOT NULL REFERENCES feed(id),
  tx_hash       TEXT NOT NULL,
  digest        BLOB NOT NULL,
  block_height  INTEGER NOT NULL,
  block_time    INTEGER NOT NULL,
  kinds         INTEGER NOT NULL CHECK (kinds BETWEEN 1 AND 15),
  item_count    INTEGER NOT NULL,
  slot_count    INTEGER NOT NULL,
  kem           TEXT,
  supersedes_tx TEXT,
  UNIQUE (tx_hash, feed_id)
) STRICT;
-- The filters of the Explorer are answered from this index alone.
CREATE INDEX record_newest_first
  ON record(feed_id, block_time DESC, mirror_seq DESC, kinds, block_height);
-- What a page of the feed should have named is looked up by block.
CREATE INDEX record_by_block   ON record(feed_id, block_height);
CREATE INDEX record_sealed     ON record(mirror_seq) WHERE kinds & 2 <> 0;
CREATE INDEX record_supersedes ON record(supersedes_tx) WHERE supersedes_tx IS NOT NULL;

-- The record itself, apart from the row that the lists read.
CREATE TABLE record_body (
  mirror_seq    INTEGER PRIMARY KEY REFERENCES record(mirror_seq),
  metadata_cbor BLOB NOT NULL
) STRICT;

-- Every key with a valid signature on the record, in the order of the signatures.
-- block_time repeats the record's, to list one signer's records in order.
CREATE TABLE record_signer (
  mirror_seq  INTEGER NOT NULL REFERENCES record(mirror_seq),
  position    INTEGER NOT NULL,
  ed25519_pub TEXT NOT NULL,
  block_time  INTEGER NOT NULL,
  PRIMARY KEY (mirror_seq, ed25519_pub)
) STRICT, WITHOUT ROWID;
CREATE INDEX record_signer_newest_first
  ON record_signer(ed25519_pub, block_time DESC, mirror_seq DESC);

-- Every content hash, by its digest. alg is the name in the registry.
CREATE TABLE record_hash (
  mirror_seq INTEGER NOT NULL REFERENCES record(mirror_seq),
  item_idx   INTEGER NOT NULL,
  alg        TEXT NOT NULL,
  digest_hex TEXT NOT NULL,
  PRIMARY KEY (mirror_seq, item_idx, alg)
) STRICT, WITHOUT ROWID;
CREATE INDEX record_hash_by_digest ON record_hash(digest_hex, alg);

-- A record that this version of the app could not read. The next one may: it tries
-- them all once, from here, without asking a gateway.
CREATE TABLE unreadable_record (
  id            INTEGER PRIMARY KEY,
  feed_id       INTEGER NOT NULL REFERENCES feed(id),
  tx_hash       TEXT NOT NULL,
  block_height  INTEGER NOT NULL,
  block_time    INTEGER NOT NULL,
  metadata_cbor BLOB NOT NULL,
  UNIQUE (feed_id, tx_hash)
) STRICT;

-- A record that an identity can open: the item, and the slot that is for it. feed_id
-- and block_time repeat the record's, to list the Inbox in order. identity_id is a row
-- in the user's database, so no foreign key.
CREATE TABLE inbox_match (
  mirror_seq  INTEGER NOT NULL REFERENCES record(mirror_seq),
  item_idx    INTEGER NOT NULL,
  slot_idx    INTEGER NOT NULL,
  identity_id TEXT NOT NULL,
  feed_id     INTEGER NOT NULL REFERENCES feed(id),
  block_time  INTEGER NOT NULL,
  PRIMARY KEY (mirror_seq, item_idx, slot_idx, identity_id)
) STRICT, WITHOUT ROWID;
CREATE INDEX inbox_match_newest_first
  ON inbox_match(feed_id, block_time DESC, mirror_seq DESC);
CREATE INDEX inbox_match_by_identity
  ON inbox_match(identity_id, feed_id, block_time DESC, mirror_seq DESC);

-- How far an identity has tried to open the records. crypto_profile is the set of
-- algorithms it tried with; a larger one starts it over.
CREATE TABLE identity_scan (
  identity_id       TEXT PRIMARY KEY,
  decrypt_watermark INTEGER NOT NULL DEFAULT 0,
  backfilled        INTEGER NOT NULL DEFAULT 0 CHECK (backfilled IN (0, 1)),
  crypto_profile    INTEGER NOT NULL DEFAULT 0
) STRICT;
