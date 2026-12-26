-- The database of what the user has here and nowhere else.
--
-- It holds no seed, private key, passphrase, or plaintext, so it is not encrypted.
-- Every table is STRICT, booleans carry CHECK (x IN (0, 1)), and times are unix
-- seconds. The public records are in a database of their own, which can be read
-- again from a gateway; the two are joined by a transaction hash or by a signing
-- key, never by a foreign key, which SQLite keeps only within one file.

-- A gateway connection. api_key_ref names a keychain entry and is never the key.
-- account says which account the key leads to: a digest of the address and the key, which
-- the key cannot be had from. Two devices with the same key at one gateway have the same.
-- One that came from another device without its key says so too.
CREATE TABLE provider (
  id                TEXT PRIMARY KEY,
  label             TEXT NOT NULL,
  base_url          TEXT NOT NULL,
  api_key_ref       TEXT,
  account           TEXT,
  capabilities_json TEXT,
  health_json       TEXT,
  is_active         INTEGER NOT NULL DEFAULT 0 CHECK (is_active IN (0, 1)),
  created_at        INTEGER NOT NULL
) STRICT;
CREATE UNIQUE INDEX provider_one_active ON provider(is_active) WHERE is_active = 1;

-- The names of keychain entries that no gateway uses, until the entries are gone. The
-- keychain cannot take part in a transaction: a new name is here before its entry is
-- made, and an old one from the moment it is replaced.
CREATE TABLE unused_key (
  name TEXT PRIMARY KEY
) STRICT, WITHOUT ROWID;

-- The public side of each identity in the vault, readable while it is locked. The
-- vault is the source; its names for the identities stay in it.
CREATE TABLE identity_meta (
  id                TEXT PRIMARY KEY,
  ed25519_pub       TEXT NOT NULL UNIQUE,
  x25519_pub        TEXT,
  xwing_pub         TEXT,
  fingerprint       TEXT NOT NULL,
  age_recipient     TEXT,
  age1pqc_recipient TEXT,
  archived          INTEGER NOT NULL DEFAULT 0 CHECK (archived IN (0, 1)),
  created_at        INTEGER NOT NULL
) STRICT;

-- The address book, by the correspondent's signing key.
CREATE TABLE contact (
  ed25519_pub      TEXT PRIMARY KEY,
  label            TEXT NOT NULL,
  fingerprint      TEXT NOT NULL,
  x25519_recipient TEXT,
  xwing_recipient  TEXT,
  verified_via     TEXT,
  verified_at      INTEGER,
  notes            TEXT,
  added_at         INTEGER NOT NULL
) STRICT;
CREATE INDEX contact_fingerprint ON contact(fingerprint);

-- A sender whose records the Inbox leaves out, by signing key: it covers what they
-- signed before and what they will sign.
CREATE TABLE blocked_sender (
  ed25519_pub TEXT PRIMARY KEY,
  blocked_at  INTEGER NOT NULL
) STRICT;

-- What the user did with a message in the Inbox. A message without a row here is
-- unread and in the Inbox. It is known by its transaction and by the SHA-256 of the
-- record: gateways can say different things about one transaction, and a mark on what
-- one of them said must not hide what another says.
-- read_set_at and dismissed_set_at tell which of two devices has the later word on each,
-- when the data of one comes to the other. So a mark that is taken back stays here as a row.
CREATE TABLE inbox_mark (
  tx_hash    TEXT NOT NULL,
  digest     BLOB NOT NULL,
  read       INTEGER NOT NULL DEFAULT 0 CHECK (read IN (0, 1)),
  dismissed  INTEGER NOT NULL DEFAULT 0 CHECK (dismissed IN (0, 1)),
  read_set_at      INTEGER NOT NULL DEFAULT 0,
  dismissed_set_at INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY (tx_hash, digest)
) STRICT, WITHOUT ROWID;

-- A publication made from this device. A removed gateway or identity leaves the
-- publication; network says which chain it went to without either. gateway_url is where
-- it went: a gateway that has another address by now is another one, and is not asked.
-- The chain can still drop the blocks it added last, and a confirmed record with them.
-- settled is set once the gateway has called it confirmed again some time later.
CREATE TABLE sent (
  poe_id              TEXT PRIMARY KEY,
  network             TEXT NOT NULL,
  tx_hash             TEXT,
  provider_id         TEXT REFERENCES provider(id) ON DELETE SET NULL,
  gateway_url         TEXT,
  identity_id         TEXT REFERENCES identity_meta(id) ON DELETE SET NULL,
  status              TEXT NOT NULL,
  -- What it says, as in record.
  scheme              INTEGER NOT NULL DEFAULT 0 CHECK (scheme IN (0, 1, 2)),
  signed              INTEGER NOT NULL DEFAULT 0 CHECK (signed IN (0, 1)),
  item_count          INTEGER NOT NULL,
  recipients_json     TEXT,
  cost_usd_micros     INTEGER,
  balance_after       INTEGER,
  created_at          INTEGER NOT NULL,
  confirmed_at        INTEGER,
  settled             INTEGER NOT NULL DEFAULT 0 CHECK (settled IN (0, 1)),
  failure_code        TEXT,
  record_cbor         BLOB,
  record_sha256       TEXT NOT NULL,
  supersedes_tx       TEXT,
  chain_verified      INTEGER CHECK (chain_verified IN (0, 1)),
  chain_verified_at   INTEGER,
  chain_mismatch      TEXT
) STRICT;
CREATE INDEX sent_newest_first ON sent(network, created_at DESC, poe_id DESC);
CREATE INDEX sent_tx           ON sent(tx_hash);
CREATE INDEX sent_status       ON sent(status);
CREATE INDEX sent_identity     ON sent(identity_id);
CREATE INDEX sent_unsettled    ON sent(confirmed_at) WHERE status = 'confirmed' AND settled = 0;

-- Which record in sent a part of a publication became. The publication is gone when it is
-- finished, and what became of it is read here. One record can be that of several parts:
-- a gateway answers the same bytes with the record it has.
-- what is that of publish_part. It tells the user that they are about to publish something
-- they have published before.
CREATE TABLE sent_part (
  publication_id TEXT NOT NULL,
  part           INTEGER NOT NULL,
  what           TEXT NOT NULL,
  poe_id         TEXT NOT NULL REFERENCES sent(poe_id) ON DELETE CASCADE,
  PRIMARY KEY (publication_id, part)
) STRICT, WITHOUT ROWID;
CREATE INDEX sent_part_what ON sent_part(what);
CREATE INDEX sent_part_poe  ON sent_part(poe_id);

-- The leaves of a published Merkle batch, in tree order. The record holds only the
-- root, and a proof of inclusion needs them all.
CREATE TABLE sent_merkle_leaves (
  poe_id     TEXT NOT NULL REFERENCES sent(poe_id) ON DELETE CASCADE,
  leaf_index INTEGER NOT NULL,
  leaf_hex   TEXT NOT NULL CHECK (length(leaf_hex) = 64 AND leaf_hex NOT GLOB '*[^0-9a-f]*'),
  PRIMARY KEY (poe_id, leaf_index)
) STRICT, WITHOUT ROWID;

-- What the user confirmed with one press and what is not finished yet. A finished one
-- is in sent.
--
-- There is no phase: what is left to do follows from what is written down. Every step
-- is written as soon as it is done, so that whoever goes on, after a failure or after a
-- restart, neither stores nor publishes anything twice.
--
-- wish is what the user wants with a record the gateway does not have: that it is
-- published, or that it is not. "unknown" is for what comes from a copy of the database,
-- which cannot tell what became of it since. One with "give-up" is not shown any more: it
-- is here only until there is an answer to the record that was sent.
-- stopped_by is what has to be put in order before it can go on. Without it, the publication
-- is running, or the answer to a record that was sent is being asked for, or the app was
-- closed.
-- budget_usd_micros is the most it may cost in all, as the user last agreed to.
-- provider_fingerprint says which account it was started on: another one could not
-- recognise the record and would charge for it again. author is the signing key (hex) of the
-- identity it is published as: on another device that can have another id, or come later
-- than the publication. A gateway is not removed while a
-- publication the user knows of is on it. A draft goes with the publication that was made
-- from it, so it is that of one at a time.
CREATE TABLE publication (
  id                   TEXT PRIMARY KEY,
  draft_id             TEXT,
  author               TEXT NOT NULL,
  provider_id          TEXT NOT NULL REFERENCES provider(id) ON DELETE CASCADE,
  provider_fingerprint TEXT NOT NULL,
  network              TEXT NOT NULL,
  budget_usd_micros    INTEGER NOT NULL CHECK (budget_usd_micros >= 0),
  wish                 TEXT NOT NULL CHECK (wish IN ('publish', 'cancel', 'give-up', 'unknown')),
  stopped_by           TEXT,
  created_at           INTEGER NOT NULL
) STRICT;
CREATE UNIQUE INDEX publication_draft ON publication(draft_id);

-- One record of a publication.
--
-- what is the same for two parts that would publish the same. A second publication of it
-- is refused while the first one is here and not given up.
-- record_cbor is what is sent, and is sent again until there is an answer: sealed or
-- signed anew, it would be another record, and paid for again. may_be_published is set
-- before it is sent and stays until the gateway has answered. poe_id is there once the
-- record is in sent.
CREATE TABLE publish_part (
  publication_id   TEXT NOT NULL REFERENCES publication(id) ON DELETE CASCADE,
  position         INTEGER NOT NULL,
  plan_json        TEXT NOT NULL,
  price_json       TEXT NOT NULL,
  what             TEXT NOT NULL,
  may_be_published INTEGER NOT NULL DEFAULT 0 CHECK (may_be_published IN (0, 1)),
  poe_id           TEXT,
  record_sha256    TEXT,
  record_cbor      BLOB,
  merkle_leaves    BLOB CHECK (length(merkle_leaves) % 32 = 0),
  PRIMARY KEY (publication_id, position)
) STRICT;
CREATE INDEX publish_part_what ON publish_part(what);

-- One file of a part, in the order of the record. A list of leaves that is to be stored
-- is the last one.
--
-- may_be_stored is set before the file is sent and stays until the gateway has said what
-- became of it: storing it is paid for even when nobody hears the answer.
-- lost_copies is how many sealed copies of it were lost while that was open. Sealed again it
-- is another file, so each of them may have been paid for on its own.
-- key_commitment begins the ciphertext of a file that is sealed with a passphrase. It is
-- public, and tells whether the passphrase for the next file is the same.
CREATE TABLE publish_file (
  publication_id     TEXT NOT NULL,
  position           INTEGER NOT NULL,
  file_index         INTEGER NOT NULL,
  enc_json           TEXT,
  key_commitment     TEXT,
  stored_sha256      TEXT,
  upload_session_id  TEXT,
  may_be_stored      INTEGER NOT NULL DEFAULT 0 CHECK (may_be_stored IN (0, 1)),
  lost_copies        INTEGER NOT NULL DEFAULT 0 CHECK (lost_copies >= 0),
  uri                TEXT,
  charged_usd_micros INTEGER,
  PRIMARY KEY (publication_id, position, file_index),
  FOREIGN KEY (publication_id, position)
    REFERENCES publish_part(publication_id, position) ON DELETE CASCADE
) STRICT;

-- What the user has in the composer. payload_json is the composer's own state and
-- must never carry a secret or plaintext.
CREATE TABLE draft (
  id           TEXT PRIMARY KEY,
  kind         TEXT NOT NULL,
  payload_json TEXT NOT NULL,
  -- The typed lines of its Merkle batch and how many leaves they are. There can be a
  -- million, and the list of the drafts needs only the number.
  merkle_text  TEXT NOT NULL,
  merkle_lines INTEGER NOT NULL,
  updated_at   INTEGER NOT NULL
) STRICT;

-- What is in the composer and saved nowhere else, as a draft has it, so that it is there
-- again after the app was closed. draft_id is the draft it was made from.
CREATE TABLE composition (
  one          INTEGER PRIMARY KEY CHECK (one = 1),
  draft_id     TEXT,
  payload_json TEXT NOT NULL,
  merkle_text  TEXT NOT NULL,
  updated_at   INTEGER NOT NULL
) STRICT;
