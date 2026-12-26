//! Saving what is public to a file of the user's choice: the bytes of a record, and the list
//! of hashes behind a Merkle commitment. The path comes from the dialog of the system.

use serde::Deserialize;
use specta::Type;
use tauri::{AppHandle, State};

use crate::db::feeds::Shown;
use crate::db::records::RecordKey;
use crate::dialogs::FileKind;
use crate::ipc::commands::compose::{parse_merkle_leaves, MerkleBatchDto};
use crate::ipc::commands::open::{not_stored, SavedDto};
use crate::ipc::commands::saving::choose_path;
use crate::ipc::commands::{shown, with_state};
use crate::ipc::error::IpcError;
use crate::native_i18n::native_strings_for;
use crate::publish::record::hex_sha256;
use crate::saves::{Destination, Saves};
use crate::state::AppState;

/// Whose bytes are to be saved.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Type)]
#[serde(rename_all = "kebab-case")]
pub enum RecordBytesDto {
    /// A record as the active gateway gave it.
    Stored(RecordKey),
    /// The one that was published from this device under this id, as it was sent.
    Sent(String),
}

/// Save the bytes of a record as they are on the chain, never encoded anew: that they are the
/// very same is what they are saved for.
///
/// # Errors
///
/// [`RecordNotStored`](crate::ipc::error::IpcErrorCode::RecordNotStored) when this device does not have them.
#[tauri::command]
pub async fn export_record_cbor(
    app: AppHandle,
    state: State<'_, AppState>,
    of: RecordBytesDto,
) -> Result<SavedDto, IpcError> {
    let (about, bytes) = with_state(&app, move |_, state| {
        let conn = state.db().get().map_err(|_| IpcError::internal())?;
        record_bytes(&conn, shown(&conn)?, &of)
    })
    .await?;
    let label = &native_strings_for(state.settings())
        .file_filter
        .label309_record;
    let kind = Some(FileKind::new(label, "cbor"));
    let name = format!("label309-{about}.cbor");
    let Some(place) = choose_path(&app, name, kind).await? else {
        return Ok(SavedDto::cancelled());
    };
    with_state(&app, move |_, state| {
        write_public_file(state.saves(), &place, &bytes)
    })
    .await
}

/// Save a composer Merkle batch's canonical **leaves-list manifest** to a file the
/// user picks through the **native save dialog**.
///
/// This is the private-manifest escape hatch: when the composer publishes a Merkle
/// batch WITHOUT uploading the manifest (root-only record), the holder still needs
/// the leaves-list to later prove which hashes were committed. This produces the
/// exact canonical-CBOR bytes the public path would have uploaded — byte-identical
/// to what a public manifest carries — so the saved file recomputes the same root.
///
/// `requires_unlock = false`, not sensitive: the manifest is public-by-design (a
/// list of the user's own leaf digests + the root — no secret, the same bytes a
/// public manifest publishes openly). The leaves are validated exactly as a
/// quote/publish would (`parse_merkle_leaves`), so a malformed leaf is a typed
/// refusal rather than a bad file.
#[tauri::command]
pub async fn save_merkle_manifest(
    app: AppHandle,
    state: State<'_, AppState>,
    batch: MerkleBatchDto,
) -> Result<SavedDto, IpcError> {
    // Validate + parse the leaves into 32-byte digests the same way a publish does,
    // then encode the canonical leaves-list. The `None` leaf-alg argument matches
    // the publish path's encoding, so the saved bytes equal what an uploaded
    // manifest would carry.
    let leaves = parse_merkle_leaves(&batch)?;
    let root = cardanowall::merkle::merkle_root(&leaves).map_err(|_| IpcError::internal())?;
    let manifest = cardanowall::merkle::encode_leaves_list(&leaves, &root, None)
        .map_err(|_| IpcError::internal())?;

    let default_name = "label309-merkle-manifest.cbor".to_string();

    let label = &native_strings_for(state.settings())
        .file_filter
        .merkle_manifest;
    let kind = Some(FileKind::new(label, "cbor"));
    let Some(place) = choose_path(&app, default_name, kind).await? else {
        return Ok(SavedDto::cancelled());
    };
    with_state(&app, move |_, state| {
        write_public_file(state.saves(), &place, &manifest)
    })
    .await
}

/// The bytes of a record, and what its file is named after: the beginning of the hash of its
/// transaction, or of its own while it is in none.
fn record_bytes(
    conn: &rusqlite::Connection,
    shown: Shown,
    of: &RecordBytesDto,
) -> Result<(String, Vec<u8>), IpcError> {
    let internal = |_| IpcError::internal();
    let found = match of {
        RecordBytesDto::Stored(key) => crate::db::records::get_exact(conn, shown, key)
            .map_err(internal)?
            .map(|(record, bytes)| (record.tx_hash, bytes)),
        RecordBytesDto::Sent(poe_id) => crate::db::sent::get(conn, poe_id)
            .map_err(internal)?
            .and_then(|row| {
                let bytes = row.record_cbor?;
                let hash = row.tx_hash.unwrap_or_else(|| hex_sha256(&bytes));
                Some((hash, bytes))
            }),
    };
    let (hash, bytes) = found.ok_or_else(not_stored)?;
    Ok((hash.chars().take(12).collect(), bytes))
}

/// Write public bytes to `place` and project the saved-file summary.
///
/// Shared by the export commands (after the native save dialog gives `place`) and
/// its tests (which drive the write without a dialog). No unlock/generation
/// gating: the bytes are public, so — unlike the plaintext saves — there is
/// nothing to fail closed on.
fn write_public_file(
    saves: &Saves,
    place: &Destination,
    bytes: &[u8],
) -> Result<SavedDto, IpcError> {
    saves.write_open_to_all(place, bytes)?;
    Ok(SavedDto {
        written: true,
        path_basename: Some(place.name()),
        bytes_written: Some(bytes.len().to_string()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::fixtures::{database, key_of, row_of, shown, take, tx, Fixture};
    use crate::ipc::error::IpcErrorCode;

    #[test]
    fn the_bytes_are_those_of_the_record_that_was_shown() {
        let (_dir, db) = database();
        let conn = db.get().unwrap();
        let of = |of: RecordBytesDto| record_bytes(&conn, shown(&conn), &of);
        let refusal = |of_what| of(of_what).unwrap_err().code;

        let cbor = Fixture::open(b"shown").cbor();
        take(&db, &[row_of(&cbor, &tx(1), 100)]);
        let key = key_of(&conn, shown(&conn), &tx(1));
        let stored = RecordBytesDto::Stored(key);
        assert_eq!(of(stored.clone()).unwrap(), (tx(1)[..12].to_string(), cbor));
        // The gateway gives another one for the same transaction by now.
        take(&db, &[Fixture::open(b"other").row(&tx(1), 100)]);
        assert_eq!(refusal(stored), IpcErrorCode::RecordNotStored);
    }

    #[test]
    fn what_was_sent_is_saved_as_it_was_sent_whatever_the_gateway_has() {
        let (_dir, db) = database();
        let conn = db.get().unwrap();
        let sent = |poe_id: &str| {
            let of = RecordBytesDto::Sent(poe_id.to_string());
            record_bytes(&conn, shown(&conn), &of)
        };
        let mut row = crate::fixtures::sent("p", "queued");
        row.record_cbor = Some(b"sent".to_vec());
        crate::db::sent::insert(&conn, &row).unwrap();
        let (name, bytes) = sent("p").unwrap();
        assert_eq!(bytes, b"sent");
        assert_eq!(name, hex_sha256(b"sent")[..12]);
        assert_eq!(sent("q").unwrap_err().code, IpcErrorCode::RecordNotStored);
    }

    #[test]
    fn write_public_file_persists_the_exact_bytes_and_reports_the_count() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("label309-cdcdcdcdcdcd.cbor");
        // Arbitrary binary payload (CBOR is not text) with a 0x00 byte, so a
        // text-only write path would corrupt it.
        let bytes: Vec<u8> = vec![0xa1, 0x61, 0x76, 0x01, 0x00, 0xff];

        let saves = Saves::new(dir.path()).unwrap();
        let place = Destination::chosen(path.clone());
        let saved = write_public_file(&saves, &place, &bytes).expect("the write succeeds");
        assert!(saved.written);
        assert_eq!(
            saved.path_basename.as_deref(),
            Some("label309-cdcdcdcdcdcd.cbor")
        );
        assert_eq!(saved.bytes_written.as_deref(), Some("6"));

        let on_disk = std::fs::read(&path).expect("the file was written");
        assert_eq!(on_disk, bytes, "the exact CBOR bytes are written");
    }
}
