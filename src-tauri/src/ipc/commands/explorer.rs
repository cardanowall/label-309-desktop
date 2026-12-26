//! Explorer commands: browse, filter, and look things up over the public records.
//!
//! Every command here reads public data, so none needs the vault unlocked. The list
//! is of the chain the active gateway serves. Every result is bounded: browsing is
//! by page, and a search returns no more than a page.

use serde::{Deserialize, Serialize};
use specta::Type;
use tauri::AppHandle;

use crate::db::models::DbRecord;
use crate::db::records::{kind, BrowseFilter};
use crate::db::search;
use crate::ipc::commands::{shown, with_state};
use crate::ipc::error::{IpcError, IpcErrorCode};
use crate::ipc::paging::{page_of, PageDto, RecordCursorDto};
use crate::network::DeploymentNetwork;

/// The minimum number of hex characters a content-hash PREFIX search requires. A
/// shorter prefix would match an impractically broad slice of the digest space,
/// so it is rejected as an invalid argument.
const MIN_PREFIX_HEX: usize = 8;

/// The length of a full content digest in hex characters (a 32-byte digest). A
/// query longer than this cannot be a valid digest and is rejected before it hits
/// the database.
const MAX_DIGEST_HEX: usize = 64;

/// One record as a row of a list. Everything but its place in the chain is worked
/// out here from the record's own bytes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct RecordSummaryDto {
    /// The order of arrival (decimal string). With `block_time` it is the row's
    /// place in the list.
    pub mirror_seq: String,
    /// The transaction hash.
    pub tx_hash: String,
    /// The SHA-256 of its bytes (hex).
    pub sha256: String,
    /// The chain it is on.
    pub network: DeploymentNetwork,
    /// The height of the block (decimal string).
    pub block_height: String,
    /// When the block was made (unix seconds, decimal string).
    pub block_time: String,
    /// Whether any item is encrypted.
    pub has_enc: bool,
    /// How many content items there are.
    pub item_count: u32,
    /// The first key with a valid signature (hex), when there is one.
    pub signer_ed25519: Option<String>,
    /// How deep the block lies (decimal string).
    pub num_confirmations: String,
}

impl From<DbRecord> for RecordSummaryDto {
    fn from(r: DbRecord) -> Self {
        Self {
            mirror_seq: r.mirror_seq.to_string(),
            tx_hash: r.tx_hash,
            sha256: r.sha256,
            network: r.network,
            block_height: r.block_height.to_string(),
            block_time: r.block_time.to_string(),
            has_enc: r.kinds & !kind::PUBLIC != 0,
            item_count: u32::try_from(r.item_count).unwrap_or(u32::MAX),
            signer_ed25519: r.signer_ed25519,
            num_confirmations: r.num_confirmations.to_string(),
        }
    }
}

/// Who can read a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum FileKind {
    /// Everyone.
    Public,
    /// The recipients it is encrypted to.
    Sealed,
    /// Whoever has the passphrase.
    Passphrase,
}

/// The renderer-facing browse filter, mapped onto the DAO [`BrowseFilter`].
///
/// 64-bit bounds are decimal strings (the bindings forbid `i64`/`u64`); the
/// command parses each present bound, ignoring an unparseable value rather than
/// failing the whole browse.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Type)]
pub struct BrowseFilterDto {
    /// Restrict to records with a file of this kind.
    pub files: Option<FileKind>,
    /// Restrict to an exact record signer (Ed25519 hex; matched lowercase).
    pub signer: Option<String>,
    /// Inclusive lower bound on block height (decimal string).
    pub block_min: Option<String>,
    /// Inclusive upper bound on block height (decimal string).
    pub block_max: Option<String>,
    /// Inclusive lower bound on block time, unix seconds (decimal string).
    pub time_min: Option<String>,
    /// Inclusive upper bound on block time, unix seconds (decimal string).
    pub time_max: Option<String>,
}

impl From<BrowseFilterDto> for BrowseFilter {
    fn from(dto: BrowseFilterDto) -> Self {
        Self {
            kind: dto.files.map(|files| match files {
                FileKind::Public => kind::PUBLIC,
                FileKind::Sealed => kind::SEALED,
                FileKind::Passphrase => kind::PASSPHRASE,
            }),
            // Empty/whitespace signers contribute no clause.
            signer: dto
                .signer
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
            block_min: parse_bound(dto.block_min),
            block_max: parse_bound(dto.block_max),
            time_min: parse_bound(dto.time_min),
            time_max: parse_bound(dto.time_max),
        }
    }
}

/// A page of the records, the newest block first, narrowed by every filter that is
/// set. `after` is the place of the last row the window has.
#[tauri::command]
pub async fn explorer_browse(
    app: AppHandle,
    filter: BrowseFilterDto,
    after: Option<RecordCursorDto>,
    limit: u32,
) -> Result<PageDto<RecordSummaryDto>, IpcError> {
    with_state(&app, move |_, state| {
        let after = after.map(|cursor| cursor.read()).transpose()?;
        let conn = state.db().get().map_err(|_| IpcError::internal())?;
        let (shown, filter) = (shown(&conn)?, filter.into());
        page_of(limit, |limit| {
            crate::db::records::browse(&conn, shown, &filter, after, limit)
        })
        .map_err(|_| IpcError::internal())
    })
    .await
}

/// The record in one transaction, or `None` if it is not here.
#[tauri::command]
pub async fn explorer_record(
    app: AppHandle,
    tx_hash: String,
) -> Result<Option<RecordSummaryDto>, IpcError> {
    with_state(&app, move |_, state| {
        let conn = state.db().get().map_err(|_| IpcError::internal())?;
        let tx_hash = tx_hash.trim().to_ascii_lowercase();
        let record = crate::db::records::get(&conn, shown(&conn)?, &tx_hash)
            .map_err(|_| IpcError::internal())?;
        Ok(record.map(RecordSummaryDto::from))
    })
    .await
}

/// Look up records committing a content digest, exactly or by prefix.
///
/// The digest is normalized to lowercase and validated as hex; a non-hex or
/// over-length (> 64 hex chars) digest is rejected. A PREFIX search additionally
/// requires at least [`MIN_PREFIX_HEX`] hex characters (an empty/too-broad prefix
/// is refused). Exact lookups use the indexed equality path; prefix lookups use
/// the indexed half-open range (never `LIKE`). The rows are those of a browse page,
/// one for each record, no more than [`search::MAX_SEARCH_RESULTS`].
#[tauri::command]
pub async fn content_hash_search(
    app: AppHandle,
    digest: String,
    prefix: bool,
) -> Result<Vec<RecordSummaryDto>, IpcError> {
    with_state(&app, move |_, state| {
        let needle = digest.trim().to_ascii_lowercase();
        validate_hex_digest(&needle, prefix)?;

        let conn = state.db().get().map_err(|_| IpcError::internal())?;
        let shown = shown(&conn)?;
        let records = if prefix {
            search::by_hash_prefix(&conn, shown, &needle)
        } else {
            search::by_hash(&conn, shown, &needle)
        }
        .map_err(|_| IpcError::internal())?;
        Ok(records.into_iter().map(RecordSummaryDto::from).collect())
    })
    .await
}

/// The records of a file, by its two hashes. Those of a file the user chose come from
/// [`hash_file`](super::files::hash_file).
#[tauri::command]
pub async fn records_of_file(
    app: AppHandle,
    sha2_256: String,
    blake2b_256: String,
) -> Result<Vec<RecordSummaryDto>, IpcError> {
    with_state(&app, move |_, state| {
        validate_hex_digest(&sha2_256, false)?;
        validate_hex_digest(&blake2b_256, false)?;
        let conn = state.db().get().map_err(|_| IpcError::internal())?;
        let records = search::by_file(&conn, shown(&conn)?, &sha2_256, &blake2b_256)
            .map_err(|_| IpcError::internal())?;
        Ok(records.into_iter().map(RecordSummaryDto::from).collect())
    })
    .await
}

// --- helpers ---------------------------------------------------------------

/// Parse an optional decimal-string bound into an `Option<i64>`, dropping a blank
/// or unparseable value (a malformed bound simply contributes no clause rather
/// than failing the whole browse).
fn parse_bound(bound: Option<String>) -> Option<i64> {
    bound.and_then(|s| s.trim().parse::<i64>().ok())
}

/// Validate a normalized (already-lowercased) content digest for a hash lookup.
///
/// Rejects an empty digest, a digest carrying a non-hex character, or one longer
/// than a full 32-byte digest. For a PREFIX search the digest must additionally be
/// at least [`MIN_PREFIX_HEX`] characters; an exact search accepts any non-empty
/// hex up to the full length.
fn validate_hex_digest(needle: &str, prefix: bool) -> Result<(), IpcError> {
    if needle.is_empty() {
        return Err(invalid_arg("A content hash to search for is required."));
    }
    if needle.len() > MAX_DIGEST_HEX {
        return Err(invalid_arg(
            "A content hash cannot be longer than 64 hexadecimal characters.",
        ));
    }
    if !needle.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(invalid_arg(
            "A content hash must be hexadecimal characters only.",
        ));
    }
    if prefix && needle.len() < MIN_PREFIX_HEX {
        return Err(invalid_arg(
            "A content-hash prefix must be at least 8 hexadecimal characters.",
        ));
    }
    Ok(())
}

/// Build the invalid-argument error the search validators raise. The renderer
/// branches on the code, not the message. This is user-input validation (a bad
/// content-hash query), so it carries `InvalidParams` — consistent with the other
/// remapped user-input branches — not the `SeedParse` code (which is for seed
/// decoding).
fn invalid_arg(message: &'static str) -> IpcError {
    IpcError::new(IpcErrorCode::InvalidParams, message)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_hex_digest_rejects_non_hex_and_overlong() {
        // Non-hex characters are rejected for both exact and prefix.
        assert_eq!(
            validate_hex_digest("zzzz1234", false).unwrap_err().code,
            IpcErrorCode::InvalidParams
        );
        // Longer than a full 32-byte digest is rejected.
        let too_long = "a".repeat(MAX_DIGEST_HEX + 1);
        assert_eq!(
            validate_hex_digest(&too_long, false).unwrap_err().code,
            IpcErrorCode::InvalidParams
        );
        // Empty is rejected.
        assert!(validate_hex_digest("", false).is_err());
    }

    #[test]
    fn validate_hex_digest_enforces_prefix_minimum() {
        // A prefix shorter than the minimum is rejected...
        let short = "a".repeat(MIN_PREFIX_HEX - 1);
        assert_eq!(
            validate_hex_digest(&short, true).unwrap_err().code,
            IpcErrorCode::InvalidParams
        );
        // ...but exactly the minimum is accepted, as is a longer prefix.
        let exact = "a".repeat(MIN_PREFIX_HEX);
        assert!(validate_hex_digest(&exact, true).is_ok());
        // The same short string is fine for an EXACT lookup (no minimum there).
        assert!(validate_hex_digest(&short, false).is_ok());
    }
}
