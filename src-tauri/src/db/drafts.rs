//! Drafts of the composer.
//!
//! A draft is what the user has entered, field by field, and not what would be published
//! of it. There is no field a secret could be in: files are named by their path, recipients
//! by their public address, and of a passphrase there is only that one is to be used.

use std::collections::HashMap;

use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use specta::Type;

use super::models::{Composition, DraftRow, ListedDraft};
use crate::publish::plan::{typed_leaves, Kem};

/// What the record of a draft would be.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "kebab-case")]
pub enum DraftKind {
    /// Anyone can read what it publishes.
    Public,
    /// Its files are sealed.
    Sealed,
    /// It has a Merkle batch and no files.
    Merkle,
}

/// Who can read the files of a draft.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "kebab-case")]
pub enum DraftMode {
    /// Everyone.
    Public,
    /// The recipients, and the user if they keep a copy.
    People,
    /// Who has the passphrase.
    Passphrase,
    /// Nobody: only their hashes are published.
    HashesOnly,
}

impl DraftMode {
    #[must_use]
    pub const fn seals(self) -> bool {
        matches!(self, Self::People | Self::Passphrase)
    }
}

/// Someone a draft is to be sealed to: one person, by whichever addresses they have.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct DraftRecipient {
    pub classical: Option<String>,
    pub post_quantum: Option<String>,
    /// Of which schemes the user added an address for this record, because the contact has
    /// none.
    pub added: Vec<Kem>,
    /// How the contact was called that they were taken from.
    pub label: Option<String>,
    /// The key the contact signs with (hex).
    pub signing_key: Option<String>,
}

/// The Merkle batch of a draft, without the lines the user typed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DraftMerkleBatch {
    /// Whether it is a part of the record. What is in it stays when the user leaves it out.
    pub is_on: bool,
    /// Whether a line is a text whose hash is the leaf, or the leaf itself.
    pub hash_each_line: bool,
    /// Whether the list of the leaves is to be stored for anyone to read.
    pub upload_manifest: bool,
    /// The paths of the files whose hashes are leaves too.
    pub files: Vec<String>,
}

/// The fields of the composer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DraftPayload {
    /// The paths of the files.
    pub files: Vec<String>,
    pub merkle: DraftMerkleBatch,
    pub mode: DraftMode,
    /// Whether the user keeps a copy they can open.
    pub seal_to_self: bool,
    pub recipients: Vec<DraftRecipient>,
    pub scheme_preference: Kem,
    pub sign: bool,
    /// The signing key (hex) of the identity it is to be published as.
    pub author: Option<String>,
    pub supersedes_tx: Option<String>,
}

impl DraftPayload {
    /// # Errors
    ///
    /// Returns the `serde_json` error, which does not happen with these types.
    pub fn to_json(&self) -> serde_json::Result<String> {
        serde_json::to_string(self)
    }

    /// # Errors
    ///
    /// Returns the `serde_json` error: every draft is written by
    /// [`to_json`](Self::to_json).
    pub fn from_json(json: &str) -> serde_json::Result<Self> {
        serde_json::from_str(json)
    }
}

pub(super) fn unreadable(column: usize, error: serde_json::Error) -> rusqlite::Error {
    let error = Box::new(error);
    rusqlite::Error::FromSqlConversionFailure(column, rusqlite::types::Type::Text, error)
}

fn kind_at(row: &Row<'_>, column: usize) -> rusqlite::Result<DraftKind> {
    let kind: String = row.get(column)?;
    serde_json::from_value(kind.into()).map_err(|error| unreadable(column, error))
}

fn payload_at(row: &Row<'_>, column: usize) -> rusqlite::Result<DraftPayload> {
    let payload: String = row.get(column)?;
    DraftPayload::from_json(&payload).map_err(|error| unreadable(column, error))
}

fn unwritable(error: serde_json::Error) -> rusqlite::Error {
    rusqlite::Error::ToSqlConversionFailure(Box::new(error))
}

/// How many leaves the typed lines of a batch are.
pub(super) fn lines_in(merkle_text: &str) -> u32 {
    u32::try_from(typed_leaves(merkle_text).count()).unwrap_or(u32::MAX)
}

/// Save a draft, a new one or another version of it.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn upsert(conn: &Connection, draft: &DraftRow) -> rusqlite::Result<()> {
    write(
        conn,
        draft,
        "ON CONFLICT(id) DO UPDATE SET \
           kind = excluded.kind, \
           payload_json = excluded.payload_json, \
           merkle_text = excluded.merkle_text, \
           merkle_lines = excluded.merkle_lines, \
           updated_at = excluded.updated_at",
    )
    .map(|_| ())
}

/// Save a draft, unless there is one with its id. Returns whether it was.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn insert(conn: &Connection, draft: &DraftRow) -> rusqlite::Result<bool> {
    write(conn, draft, "ON CONFLICT(id) DO NOTHING").map(|written| written > 0)
}

fn write(conn: &Connection, draft: &DraftRow, conflict: &str) -> rusqlite::Result<usize> {
    conn.execute(
        &format!(
            "INSERT INTO draft (id, kind, payload_json, merkle_text, merkle_lines, updated_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6) {conflict}"
        ),
        params![
            draft.id,
            serde_json::to_value(draft.kind)
                .map_err(unwritable)?
                .as_str(),
            draft.payload.to_json().map_err(unwritable)?,
            draft.merkle_text,
            lines_in(&draft.merkle_text),
            draft.updated_at,
        ],
    )
}

/// Keep what is in the composer, or, with `None`, nothing.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn keep_composition(
    conn: &Connection,
    composition: Option<&Composition>,
) -> rusqlite::Result<()> {
    let Some(composition) = composition else {
        return conn.execute("DELETE FROM composition", []).map(|_| ());
    };
    conn.execute(
        "INSERT OR REPLACE INTO composition \
         (one, draft_id, payload_json, merkle_text, updated_at) VALUES (1, ?1, ?2, ?3, ?4)",
        params![
            composition.draft_id,
            composition.payload.to_json().map_err(unwritable)?,
            composition.merkle_text,
            composition.updated_at,
        ],
    )
    .map(|_| ())
}

/// What was in the composer when the app was closed, if it was saved nowhere else, and the
/// publication of the draft it was made from that is not finished.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn kept_composition(
    conn: &Connection,
) -> rusqlite::Result<Option<(Composition, Option<String>)>> {
    conn.query_row(
        "SELECT draft_id, payload_json, merkle_text, updated_at, \
            (SELECT id FROM publication WHERE draft_id = composition.draft_id) \
         FROM composition",
        [],
        |row| {
            let composition = Composition {
                draft_id: row.get(0)?,
                payload: payload_at(row, 1)?,
                merkle_text: row.get(2)?,
                updated_at: row.get(3)?,
            };
            Ok((composition, row.get(4)?))
        },
    )
    .optional()
}

/// The draft `id`, if there is one, and the publication that is not finished and was made
/// from it. Both are of the same moment, for the draft goes when the publication ends.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn get_with_publication(
    conn: &Connection,
    id: &str,
) -> rusqlite::Result<Option<(DraftRow, Option<String>)>> {
    let tx = conn.unchecked_transaction()?;
    let Some(draft) = get(&tx, id)? else {
        return Ok(None);
    };
    let publication = tx
        .query_row(
            "SELECT id FROM publication WHERE draft_id = ?1",
            [id],
            |row| row.get(0),
        )
        .optional()?;
    Ok(Some((draft, publication)))
}

/// The draft `id`, if there is one.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn get(conn: &Connection, id: &str) -> rusqlite::Result<Option<DraftRow>> {
    conn.query_row(
        "SELECT id, kind, payload_json, merkle_text, updated_at FROM draft WHERE id = ?1",
        [id],
        |row| {
            Ok(DraftRow {
                id: row.get(0)?,
                kind: kind_at(row, 1)?,
                payload: payload_at(row, 2)?,
                merkle_text: row.get(3)?,
                updated_at: row.get(4)?,
            })
        },
    )
    .optional()
}

/// The text of a draft with the name of each file in the place of its path, or with as much
/// of the path before it as tells two files of one name apart. The user chose the files on
/// another device, and what is at the same path on this one can be anything. Nothing is ever
/// read under a path without its beginning: see [`open_regular`](crate::files::open_regular).
///
/// # Errors
///
/// Returns an error if it is not the text of a draft.
pub(super) fn without_places(payload: &str) -> rusqlite::Result<String> {
    let unreadable = |error| unreadable(0, error);
    let mut payload = DraftPayload::from_json(payload).map_err(unreadable)?;
    let mut names: HashMap<String, String> = HashMap::new();
    let batch = &mut payload.merkle.files;
    for path in payload.files.iter_mut().chain(batch) {
        let name = names.get(path).cloned().unwrap_or_else(|| {
            let mut name = String::new();
            for part in parts_of(path) {
                name = if name.is_empty() {
                    part.to_string()
                } else {
                    format!("{part}/{name}")
                };
                if names.values().all(|known| *known != name) {
                    break;
                }
            }
            name
        });
        let path = std::mem::replace(path, name.clone());
        names.insert(path, name);
    }
    payload.to_json().map_err(unreadable)
}

/// Whether both are one draft: everything in them is the same, and each file is in the same
/// place, as far as both say where it is. Of one that came from another device only the name
/// is known, until the user finds the file again.
///
/// # Errors
///
/// Returns an error if one of them has not the text of a draft.
pub(super) fn is_the_same(one: &Written, other: &Written) -> rusqlite::Result<bool> {
    let names = without_places(&one.payload)?;
    let is_same = one.kind == other.kind
        && one.merkle_text == other.merkle_text
        && names == without_places(&other.payload)?;
    if !is_same {
        return Ok(false);
    }
    let paths = |payload: &str| -> rusqlite::Result<Vec<String>> {
        let payload = DraftPayload::from_json(payload).map_err(|error| unreadable(0, error))?;
        Ok(payload
            .files
            .into_iter()
            .chain(payload.merkle.files)
            .collect())
    };
    let (one, other, names) = (paths(&one.payload)?, paths(&other.payload)?, paths(&names)?);
    let mut files = one.iter().zip(&other).zip(&names);
    Ok(files.all(|((one, other), name)| one == other || one == name || other == name))
}

/// What a path of any system is made of, from its end: the name, the folder, and so on, and
/// then without end something in the place of what is not there. None of it makes a path one
/// that has its beginning.
pub(super) fn parts_of(path: &str) -> impl Iterator<Item = &str> {
    let parts = path.rsplit(['/', '\\']);
    parts
        .map(|part| part.trim_end_matches(':'))
        .map(|part| {
            if matches!(part, "" | "." | "..") {
                "_"
            } else {
                part
            }
        })
        .chain(std::iter::repeat("_"))
}

/// A draft as it is written down, but for its id and its time.
pub(super) struct Written {
    pub(super) kind: String,
    pub(super) payload: String,
    pub(super) merkle_text: String,
}

/// The draft `id` as it is written down.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub(super) fn text_of(conn: &Connection, id: &str) -> rusqlite::Result<Option<Written>> {
    conn.query_row(
        "SELECT kind, payload_json, merkle_text FROM main.draft WHERE id = ?1",
        [id],
        |row| {
            Ok(Written {
                kind: row.get(0)?,
                payload: row.get(1)?,
                merkle_text: row.get(2)?,
            })
        },
    )
    .optional()
}

/// Every draft, the one that was saved last first.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn list(conn: &Connection) -> rusqlite::Result<Vec<ListedDraft>> {
    conn.prepare(
        "SELECT id, kind, payload_json, merkle_lines, updated_at FROM draft \
         ORDER BY updated_at DESC, id",
    )?
    .query_map([], |row| {
        Ok(ListedDraft {
            id: row.get(0)?,
            kind: kind_at(row, 1)?,
            payload: payload_at(row, 2)?,
            merkle_lines: row.get(3)?,
            updated_at: row.get(4)?,
        })
    })?
    .collect()
}

/// Delete the draft `id`.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn delete(conn: &Connection, id: &str) -> rusqlite::Result<()> {
    conn.execute("DELETE FROM draft WHERE id = ?1", [id])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures;

    #[test]
    fn the_draft_that_was_saved_last_comes_first_and_is_there_once() {
        let (_dir, db) = fixtures::database();
        let conn = db.get().unwrap();
        let draft = |id: &str, updated_at| DraftRow {
            updated_at,
            ..fixtures::draft(id)
        };
        upsert(&conn, &draft("a", 1)).unwrap();
        upsert(&conn, &draft("b", 2)).unwrap();
        let again = DraftRow {
            kind: DraftKind::Merkle,
            payload: DraftPayload {
                mode: DraftMode::Passphrase,
                ..draft("a", 3).payload
            },
            ..draft("a", 3)
        };
        upsert(&conn, &again).unwrap();
        let ids = |conn: &Connection| -> Vec<(String, DraftKind)> {
            let drafts = list(conn).unwrap().into_iter();
            drafts.map(|draft| (draft.id, draft.kind)).collect()
        };
        let both = [("a", DraftKind::Merkle), ("b", DraftKind::Public)];
        assert_eq!(ids(&conn), both.map(|(id, kind)| (id.to_string(), kind)));
        let known = get_with_publication(&conn, "a").unwrap().unwrap();
        assert_eq!(known, (again.clone(), None));
        delete(&conn, "b").unwrap();
        assert_eq!(get(&conn, "b").unwrap(), None);
        assert_eq!(get(&conn, "a").unwrap(), Some(again));
    }

    #[test]
    fn a_draft_that_is_put_back_takes_the_place_of_no_other() {
        let (_dir, db) = fixtures::database();
        let conn = db.get().unwrap();
        let newer = DraftRow {
            updated_at: 5,
            ..fixtures::draft("a")
        };
        upsert(&conn, &newer).unwrap();
        assert!(!insert(&conn, &fixtures::draft("a")).unwrap());
        assert_eq!(get(&conn, "a").unwrap(), Some(newer));
        delete(&conn, "a").unwrap();
        assert!(insert(&conn, &fixtures::draft("a")).unwrap());
        assert_eq!(get(&conn, "a").unwrap(), Some(fixtures::draft("a")));
    }

    #[test]
    fn the_typed_lines_of_a_draft_are_kept_as_they_are_and_counted_in_the_list() {
        let (_dir, db) = fixtures::database();
        let conn = db.get().unwrap();
        let draft = DraftRow {
            merkle_text: "  one \n\n \ntwo".to_string(),
            ..fixtures::draft("a")
        };
        upsert(&conn, &draft).unwrap();
        assert_eq!(list(&conn).unwrap()[0].merkle_lines, 2);
        assert_eq!(get(&conn, "a").unwrap(), Some(draft));
    }

    #[test]
    fn what_was_composed_last_is_kept_until_it_is_saved() {
        let (_dir, db) = fixtures::database();
        let conn = db.get().unwrap();
        assert_eq!(kept_composition(&conn).unwrap(), None);
        for (draft_id, text) in [(None, "one"), (Some("d".to_string()), "two")] {
            let composition = Composition {
                draft_id,
                payload: fixtures::draft("d").payload,
                merkle_text: text.to_string(),
                updated_at: 1,
            };
            keep_composition(&conn, Some(&composition)).unwrap();
            let kept = kept_composition(&conn).unwrap();
            assert_eq!(kept, Some((composition, None)));
        }
        keep_composition(&conn, None).unwrap();
        assert_eq!(kept_composition(&conn).unwrap(), None);
    }
}
