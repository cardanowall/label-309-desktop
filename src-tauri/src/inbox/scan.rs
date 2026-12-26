//! The per-identity trial-decrypt scan: the pure batch core plus the pass that
//! drives it over the sealed records.
//!
//! ## Two positions
//!
//! How far a gateway's feed has been read needs no key and moves while the vault is
//! locked. How far an identity has tried to open the records is another matter, and
//! is what is kept here: for each unlocked identity a pass tries every sealed record
//! above that identity's watermark, stores what it opens, and moves the watermark.
//! So an old seed that is imported finds its old messages among the records that are
//! already here, without asking a gateway.
//!
//! ## Why the watermark never goes back
//!
//! `record.mirror_seq` grows in the order in which records arrive and is never used
//! twice, whatever their blocks are. A record that arrives late, from a block far
//! below the others, still lands above every watermark. One that moves to another
//! block keeps its number and its bytes, so there is nothing new to try. And a
//! record is never deleted on its own: only the whole file is, with the watermarks
//! in it.
//!
//! ## Public records are left out by what they are, not by a secret
//!
//! Only records with a sealed item are read, by a column worked out from the
//! validated bytes when the record was taken in. A record without one cannot match,
//! so moving past it is right. Neither this nor skipping an identity that has tried
//! the record already depends on the result of a decryption.

use std::collections::{BTreeMap, HashMap, HashSet};

use cardanowall::poe_standard::{validate_poe_record, ItemEntry, ValidateResult, ValidatorOptions};
use cardanowall::sealed_poe::SealedEnvelope;

use crate::db::models::InboxMatch;
use crate::db::records::ScanRecord;
use crate::db::scans::{self, IdentityScan};
use crate::ipc::error::IpcError;
use crate::record_view::envelope_from_item;
use crate::state::AppState;
use crate::vault::session::IdentityRecipientKeys;

use super::{InboxArrival, CRYPTO_PROFILE, INBOX_SCAN_BATCH, NOTIFY_RECENCY_WINDOW_SECS};

/// One sealed item of a record, projected for trial-decrypt: its index, the
/// recipient envelope, and the content-hash map bound into the slots transcript.
struct SealedItem {
    item_idx: i64,
    envelope: SealedEnvelope,
    hashes: BTreeMap<String, Vec<u8>>,
    /// The number of recipient slots in the envelope — the work unit each
    /// per-identity trial-decrypt of this item costs against the cycle budget.
    slot_count: u64,
}

/// The result of trial-decrypting one batch of sealed records.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct BatchOutcome {
    /// The matches discovered in this batch, ready to store.
    pub matches: Vec<InboxMatch>,
    /// Items skipped because their envelope failed the SDK's structural asserts
    /// (malformed or oversize) — counted, never fatal.
    pub dropped: u32,
    /// The number of records actually processed before the batch returned. Equal
    /// to the batch length on a clean run; fewer when a cancel / stale generation
    /// or the work budget stopped it mid-batch. The orchestrator adds THIS (not
    /// the batch length) to the scanned tally so a mid-batch stop does not
    /// over-report.
    pub processed: u32,
    /// The number of trial-decrypt slots attempted in this batch (the per-cycle
    /// work-budget unit). The orchestrator subtracts this from the remaining
    /// budget; work is records × sealed-items × lagging-identities × slots, which
    /// a flooded feed can multiply far beyond the record count.
    pub slots_attempted: u64,
    /// Whether the batch stopped early — on cancel / a stale unlock generation, or
    /// on the work budget running out mid-batch. When `true` the caller advances
    /// the watermark only through the fully-processed prefix (`processed` records),
    /// never past the unscanned tail.
    pub stopped: bool,
    /// Whether the stop was specifically the work budget running out (vs cancel /
    /// stale). The orchestrator self-wakes for a budget stop and abandons for a
    /// cancel/stale stop.
    pub budget_exhausted: bool,
}

/// Trial-decrypt a batch of sealed records against the lagging identities — the
/// security-critical core. Pure: no DB, no Tauri, no session. Fully unit-testable
/// with synthetic records and bundles built from test seeds.
///
/// For each record it re-validates the CBOR (a record was validated when it was
/// stored, so a failure means damaged bytes → counted `dropped`, skipped), projects each
/// sealed item, then trial-decrypts every item against every **lagging** identity
/// (those whose watermark is below the record's seq). There is deliberately **no
/// secret-dependent early-out**: a match never short-circuits the remaining items
/// or identities, and the SDK itself processes all slots internally. The only
/// skips are on public metadata (a public/non-sealed item, an already-scanned
/// identity) and on cancel / stale generation, checked **per record** so a lock
/// is observed within one record.
///
/// `progress` maps an identity to how far it has come; it is lagging for a record at
/// `seq` iff its watermark is below `seq`. An identity that is not in the map is not
/// part of the pass and is left out.
///
/// `slot_budget` is the remaining per-cycle trial-decrypt work, measured in slots
/// (`envelope.slots.len()` per trial-decrypt call). Real work is records ×
/// sealed-items × lagging-identities × slots, which a flooded or near-cap feed
/// multiplies far beyond the record count, so the budget is on slots rather than
/// records. When the remaining budget is exhausted the batch stops between records
/// — like a cancel — so the orchestrator does NOT advance past the unscanned tail
/// and self-wakes to continue.
///
/// A per-item trial-decrypt `Err` (a malformed/oversize envelope, which the SDK
/// rejects before any decapsulation work) skips **that item only** — counted,
/// other items and identities still tested — which is strictly more correct than
/// dropping the whole record when a sibling item may be valid.
pub fn scan_batch(
    records: &[ScanRecord],
    keys: &[IdentityRecipientKeys],
    progress: &HashMap<String, IdentityScan>,
    slot_budget: u64,
    should_continue: &dyn Fn() -> bool,
) -> BatchOutcome {
    let mut outcome = BatchOutcome::default();

    for record in records {
        // Per-record cancel / stale check: bail within one record of a lock so an
        // in-flight batch releases the session read guard promptly. The watermark
        // is committed per batch by the orchestrator, so a stop here is resumable.
        if !should_continue() {
            outcome.stopped = true;
            return outcome;
        }
        // Per-record work-budget check (between records, so a record is never
        // half-scanned): if the remaining budget cannot cover even one more
        // slot of work, stop and let the orchestrator self-wake. Like the cancel
        // stop, the watermark is not advanced past the unprocessed tail.
        if outcome.slots_attempted >= slot_budget {
            outcome.stopped = true;
            outcome.budget_exhausted = true;
            return outcome;
        }

        let seq = record.mirror_seq;
        let items = match validate_record_items(&record.metadata_cbor) {
            Some(items) => items,
            None => {
                // One damaged row must not end the pass.
                outcome.dropped += 1;
                outcome.processed += 1;
                continue;
            }
        };
        let sealed = project_sealed_items(&items);

        for sealed_item in &sealed {
            for identity in keys {
                // Only identities that have not yet reached this seq are lagging;
                // a caught-up identity already scanned this record. This is a
                // filter on the public watermark, not on a decrypt outcome.
                let tried = progress.get(identity.identity_id());
                if tried.is_none_or(|scan| scan.watermark >= seq) {
                    continue;
                }
                // Account the slot work of this trial-decrypt against the budget.
                // The envelope's slot count is bounded by the SDK's structural
                // assert (MAX_SLOTS) and the 64 KiB ingest cap, so this never
                // overflows; an envelope with no slots still costs one unit so a
                // flood of empty envelopes cannot run the budget for free.
                outcome.slots_attempted += sealed_item.slot_count.max(1);
                match identity.trial_decrypt(&sealed_item.envelope, &sealed_item.hashes) {
                    // `trial_decrypt` zeroizes the recovered CEK internally and
                    // returns only the matched slot index — no secret escapes the
                    // wrapper. The inbox needs only the index to attribute the match.
                    Ok(Some(slot_idx)) => {
                        outcome.matches.push(InboxMatch {
                            mirror_seq: seq,
                            item_idx: sealed_item.item_idx,
                            slot_idx: slot_idx as i64,
                            identity_id: identity.identity_id().to_string(),
                        });
                    }
                    Ok(None) => {}
                    Err(_) => {
                        // A malformed/oversize envelope: the SDK rejected its
                        // structure before any decapsulation, so this is bounded
                        // work. Skip this item for this identity, count it once per
                        // (item, identity) attempt, and keep going — a sibling item
                        // may still be valid.
                        outcome.dropped += 1;
                    }
                }
            }
        }
        outcome.processed += 1;
    }

    outcome
}

/// How a pass ended.
#[derive(Debug, Default)]
pub enum PassEnd {
    /// Every identity has tried every record there was when the pass began.
    #[default]
    Done,
    /// The work budget ran out first. The next pass should follow soon, instead of
    /// after a whole interval.
    OutOfBudget,
    /// An identity was removed meanwhile, or another pass went on from the same place.
    /// The next one should follow soon as well.
    Overtaken,
    /// It was cancelled, or the vault was locked meanwhile.
    Stopped,
    /// It could not go on.
    Failed(IpcError),
}

/// What a scan pass did. Whatever its end, what is counted here is stored, and the
/// next pass goes on from there.
#[derive(Debug, Default)]
pub struct PassOutcome {
    /// How it ended.
    pub end: PassEnd,
    /// The matches it found.
    pub matched: u32,
    /// The sealed records it tried.
    pub scanned: u32,
    /// The items it left out: a malformed envelope, or a damaged record.
    pub dropped: u32,
    /// The messages to tell the user about. A pass that finds them and fails later
    /// still has them: no later pass finds them again. They never cross the IPC
    /// boundary.
    pub arrivals: Vec<InboxArrival>,
}

/// Run a full trial-decrypt pass over the sealed records for every unlocked
/// identity, committing matches and moving watermarks batch by batch.
///
/// Each batch is decrypted **inside** [`AppState::with_recipient_keys`], so an
/// identity's recipient keys exist only while the session's read guard is held, and
/// is written **after** that closure returns. A lock therefore waits for one record
/// at most (see [`scan_batch`]), and no copy of a key is left behind.
///
/// 1. An identity that tried with fewer algorithms than this build knows
///    ([`CRYPTO_PROFILE`]) starts over. Storing a match twice changes nothing.
/// 2. The highest `mirror_seq` is read once, as the end of the pass.
/// 3. The sealed records from the lowest watermark to that end are read in batches.
///    With each, the matches are stored and every lagging identity is moved to the
///    last record that was fully processed, in one transaction. A record is
///    processed whole or not at all, so a stop in the middle loses nothing, and a
///    record that costs more than the whole budget is still passed. If one of the
///    identities is no longer where the pass knows it to be, nothing is stored.
/// 4. At the end every identity is moved past the public records that remain and
///    counts as caught up.
///
/// `should_continue` returns `false` once the pass is cancelled or the vault has
/// been locked since it began. `slot_budget` is the work the pass may do, in slots;
/// production passes [`super::MAX_DECRYPT_SLOTS_PER_CYCLE`].
pub fn run_pass(
    state: &AppState,
    slot_budget: u64,
    should_continue: &dyn Fn() -> bool,
) -> PassOutcome {
    let mut outcome = PassOutcome::default();
    outcome.end = match pass(state, slot_budget, should_continue, &mut outcome) {
        Ok(end) => end,
        Err(err) => PassEnd::Failed(err),
    };
    outcome
}

fn pass(
    state: &AppState,
    slot_budget: u64,
    should_continue: &dyn Fn() -> bool,
    outcome: &mut PassOutcome,
) -> Result<PassEnd, IpcError> {
    let internal = |_| IpcError::internal();
    // Old messages keep the time of their block however late they are found.
    let news_since = crate::db::now_secs() - NOTIFY_RECENCY_WINDOW_SECS;
    let mut conn = state.db().get().map_err(|_| IpcError::internal())?;

    // Fails when the vault is locked. Only the ids are read here, so no key is
    // derived.
    let mut stored: HashMap<String, IdentityScan> = HashMap::new();
    let mut progress = HashMap::new();
    for id in state.with_session(|session| Ok(session.identity_ids()))? {
        let mut scan = scans::get(&conn, &id).map_err(internal)?;
        stored.insert(id.clone(), scan);
        if scan.crypto_profile < CRYPTO_PROFILE {
            scan = IdentityScan {
                crypto_profile: CRYPTO_PROFILE,
                ..IdentityScan::default()
            };
        }
        progress.insert(id, scan);
    }
    // Only an identity that had caught up before has news. For another one the
    // records are its past.
    let caught_up: HashSet<String> = progress
        .iter()
        .filter(|(_, scan)| scan.backfilled)
        .map(|(id, _)| id.clone())
        .collect();

    let end = crate::db::records::max_mirror_seq(&conn)
        .map_err(internal)?
        .unwrap_or(0);
    let mut cursor = progress.values().map(|p| p.watermark).min().unwrap_or(end);
    let mut slots_used: u64 = 0;
    while cursor < end {
        if !should_continue() {
            return Ok(PassEnd::Stopped);
        }
        let remaining_budget = slot_budget.saturating_sub(slots_used);
        if remaining_budget == 0 {
            return Ok(PassEnd::OutOfBudget);
        }

        let batch =
            crate::db::records::list_sealed_for_scan(&conn, cursor, end, INBOX_SCAN_BATCH as i64)
                .map_err(internal)?;
        if batch.is_empty() {
            break;
        }

        let found = state.with_recipient_keys(|_generation, keys| {
            scan_batch(&batch, keys, &progress, remaining_budget, should_continue)
        })?;
        slots_used = slots_used.saturating_add(found.slots_attempted);

        // A batch that stopped has done its first `processed` records. The public ones
        // between them cannot match.
        let done = &batch[..found.processed as usize];
        if let Some(last) = done.last() {
            cursor = last.mirror_seq;
            advance(&mut progress, cursor);
            if !commit(&mut conn, &found.matches, &mut stored, &progress).map_err(internal)? {
                return Ok(PassEnd::Overtaken);
            }
            outcome.matched += found.matches.len() as u32;
            outcome.scanned += found.processed;
            outcome.dropped += found.dropped;
            for m in &found.matches {
                if !caught_up.contains(&m.identity_id) {
                    continue;
                }
                // Of what another gateway brought, there is nothing to show until the user is
                // back at that one.
                let news = crate::provider::shown(&conn).and_then(|shown| {
                    crate::db::inbox::news(&conn, shown, m.mirror_seq, news_since)
                });
                if let Some(tx_hash) = news.map_err(internal)? {
                    outcome.arrivals.push(InboxArrival {
                        identity_id: m.identity_id.clone(),
                        tx_hash,
                    });
                }
            }
        }

        if found.budget_exhausted {
            return Ok(PassEnd::OutOfBudget);
        }
        if found.stopped {
            return Ok(PassEnd::Stopped);
        }
    }

    advance(&mut progress, end);
    for scan in progress.values_mut() {
        scan.backfilled = true;
    }
    if !commit(&mut conn, &[], &mut stored, &progress).map_err(internal)? {
        return Ok(PassEnd::Overtaken);
    }
    Ok(PassEnd::Done)
}

/// Move every identity that is below `seq` to it.
fn advance(progress: &mut HashMap<String, IdentityScan>, seq: i64) {
    for scan in progress.values_mut() {
        scan.watermark = scan.watermark.max(seq);
    }
}

/// Store the matches, and move each identity on from where it is `stored` to be. Returns
/// whether all of them were there; otherwise nothing is stored.
fn commit(
    conn: &mut rusqlite::Connection,
    matches: &[InboxMatch],
    stored: &mut HashMap<String, IdentityScan>,
    progress: &HashMap<String, IdentityScan>,
) -> rusqlite::Result<bool> {
    let changed: Vec<_> = progress
        .iter()
        .filter(|(id, scan)| stored.get(*id) != Some(scan))
        .collect();
    if changed.is_empty() {
        return Ok(true);
    }
    let tx = conn.transaction()?;
    for (id, scan) in &changed {
        let from = stored.get(*id).copied().unwrap_or_default();
        if !scans::advance(&tx, id, from, **scan)? {
            return Ok(false);
        }
    }
    for m in matches {
        crate::db::inbox::insert_match(&tx, m)?;
    }
    tx.commit()?;
    stored.clone_from(progress);
    Ok(true)
}

/// Decode + validate a record's CBOR to its items, or `None` if it does not
/// re-validate or carries no items.
fn validate_record_items(metadata_cbor: &[u8]) -> Option<Vec<ItemEntry>> {
    match validate_poe_record(metadata_cbor, &ValidatorOptions::default()) {
        ValidateResult::Ok { record, .. } => record.items.clone(),
        ValidateResult::Fail { .. } => None,
    }
}

/// Project a record's items to its sealed, trial-decryptable subset (public items
/// yield `None` and are dropped here).
fn project_sealed_items(items: &[ItemEntry]) -> Vec<SealedItem> {
    items
        .iter()
        .enumerate()
        .filter_map(|(idx, item)| {
            let envelope = envelope_from_item(item)?;
            let slot_count = envelope.slots.len() as u64;
            Some(SealedItem {
                item_idx: idx as i64,
                envelope,
                hashes: item.hashes.iter().cloned().collect(),
                slot_count,
            })
        })
        .collect()
}
