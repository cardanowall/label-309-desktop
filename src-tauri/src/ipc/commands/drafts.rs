//! Drafts: what the composer has, put aside for later.
//!
//! The window saves the fields of the composer and gets the same fields back. The files in
//! them are numbers there and paths here, for a number is good only until the app is
//! closed.

use std::path::Path;

use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use specta::Type;
use tauri::AppHandle;

use super::with_state;
use crate::clock::now_unix;
use crate::db::drafts::{
    self, DraftKind, DraftMerkleBatch, DraftMode, DraftPayload, DraftRecipient,
};
use crate::db::identities;
use crate::db::models::{Composition, DraftRow, ListedDraft};
use crate::files::{ChosenFileDto, ChosenFiles, FileId};
use crate::ipc::error::{IpcError, IpcErrorCode};
use crate::publish::plan::Kem;

/// A draft in the list of them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct DraftDto {
    pub id: String,
    pub kind: DraftKind,
    pub mode: DraftMode,
    /// Whether the user keeps a copy they can open, if it is sealed to people.
    pub seal_to_self: bool,
    /// The names of its files.
    pub files: Vec<String>,
    /// How many leaves its Merkle batch has, of files and of lines, if the user has not left
    /// it out.
    pub leaf_count: u32,
    pub recipient_count: u32,
    /// What those of the recipients are called that are contacts.
    pub contacts: Vec<String>,
    /// Unix seconds, as a decimal number.
    pub updated_at: String,
}

/// The Merkle batch as the composer has it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct DraftBatchDto {
    /// Whether it is a part of the record. What is in it stays when the user leaves it out.
    pub is_on: bool,
    /// What the user typed.
    pub text: String,
    /// Whether a line of it is a text whose hash is the leaf, or the leaf itself.
    pub hash_each_line: bool,
    /// Whether the list of the leaves is to be stored for anyone to read.
    pub upload_manifest: bool,
    /// The files whose hashes are leaves too.
    pub files: Vec<FileId>,
}

/// Whom a draft is to be published as.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "kebab-case")]
pub enum DraftAuthorDto {
    /// The identity with this id.
    Identity(String),
    /// One that is not in the vault any more, by its signing key (hex).
    Gone(String),
}

/// The fields of the composer, as the user has filled them in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct DraftFieldsDto {
    pub files: Vec<FileId>,
    pub merkle: DraftBatchDto,
    pub mode: DraftMode,
    /// Whether the user keeps a copy they can open.
    pub seal_to_self: bool,
    pub recipients: Vec<DraftRecipient>,
    pub scheme_preference: Kem,
    pub sign: bool,
    pub author: Option<DraftAuthorDto>,
    pub supersedes_tx: Option<String>,
}

/// What a draft has in it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct DraftContentDto {
    pub fields: DraftFieldsDto,
    /// Every file in them. One that is gone is among them too, and is found missing when
    /// it is hashed.
    pub files: Vec<ChosenFileDto>,
    /// When it was saved (unix seconds, as a decimal number).
    pub updated_at: String,
    /// The publication that was made from it and is not finished. The same must not be
    /// published a second time beside it.
    pub publication_id: Option<String>,
}

/// The drafts, the one that was saved last first.
#[tauri::command]
pub async fn draft_list(app: AppHandle) -> Result<Vec<DraftDto>, IpcError> {
    with_state(&app, |_, state| {
        let conn = state.db().get().map_err(|_| IpcError::internal())?;
        let drafts = drafts::list(&conn).map_err(|_| IpcError::internal())?;
        Ok(drafts.into_iter().map(listed).collect())
    })
    .await
}

/// What the draft `id` has in it, or `null` if there is no such draft.
#[tauri::command]
pub async fn draft_load(app: AppHandle, id: String) -> Result<Option<DraftContentDto>, IpcError> {
    with_state(&app, move |_, state| {
        let conn = state.db().get().map_err(|_| IpcError::internal())?;
        drafts::get_with_publication(&conn, &id)
            .map_err(|_| IpcError::internal())?
            .map(|(draft, publication)| {
                let updated_at = draft.updated_at;
                content(
                    &conn,
                    state.files(),
                    draft.payload,
                    draft.merkle_text,
                    updated_at,
                    publication,
                )
            })
            .transpose()
    })
    .await
}

/// Save the fields of the composer as the draft `id`, a UUID that the window gave it.
#[tauri::command]
pub async fn draft_save(
    app: AppHandle,
    id: String,
    fields: DraftFieldsDto,
) -> Result<(), IpcError> {
    with_state(&app, move |_, state| {
        let conn = state.db().get().map_err(|_| IpcError::internal())?;
        let draft = draft(&conn, state.files(), &id, fields, now_unix())?;
        drafts::upsert(&conn, &draft).map_err(|_| IpcError::internal())
    })
    .await
}

/// Have a draft again that was deleted, with what was in it and as old as it was. If there
/// is another one under its id by now, it is put beside that.
#[tauri::command]
pub async fn draft_put_back(
    app: AppHandle,
    id: String,
    fields: DraftFieldsDto,
    updated_at: String,
) -> Result<(), IpcError> {
    with_state(&app, move |_, state| {
        let updated_at = updated_at.parse().map_err(|_| no_time())?;
        let conn = state.db().get().map_err(|_| IpcError::internal())?;
        let draft = draft(&conn, state.files(), &id, fields, updated_at)?;
        put_back(&conn, draft).map_err(|_| IpcError::internal())
    })
    .await
}

fn put_back(conn: &Connection, draft: DraftRow) -> rusqlite::Result<()> {
    if !drafts::insert(conn, &draft)? {
        let id = uuid::Uuid::new_v4().to_string();
        drafts::insert(conn, &DraftRow { id, ..draft })?;
    }
    Ok(())
}

fn no_time() -> IpcError {
    IpcError::new(IpcErrorCode::InvalidParams, "That is no time.")
}

fn draft(
    conn: &Connection,
    chosen: &ChosenFiles,
    id: &str,
    fields: DraftFieldsDto,
    updated_at: i64,
) -> Result<DraftRow, IpcError> {
    let kind = kind(&fields);
    let (payload, merkle_text) = payload(conn, chosen, fields)?;
    Ok(DraftRow {
        id: draft_id(id)?,
        kind,
        payload,
        merkle_text,
        updated_at,
    })
}

fn draft_id(id: &str) -> Result<String, IpcError> {
    uuid::Uuid::parse_str(id)
        .map(|id| id.to_string())
        .map_err(|_| {
            IpcError::new(
                IpcErrorCode::InvalidParams,
                "That is not the id of a draft.",
            )
        })
}

/// What is in the composer, and the draft it was made from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct CompositionDto {
    pub draft_id: Option<String>,
    pub fields: DraftFieldsDto,
}

/// What was in the composer when the app was closed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct KeptCompositionDto {
    pub draft_id: Option<String>,
    pub content: DraftContentDto,
}

/// Keep what is in the composer and saved nowhere else, for when the app is closed. Without
/// a composition there is nothing to keep.
#[tauri::command]
pub async fn composition_keep(
    app: AppHandle,
    composition: Option<CompositionDto>,
) -> Result<(), IpcError> {
    with_state(&app, move |_, state| {
        let conn = state.db().get().map_err(|_| IpcError::internal())?;
        let composition = composition
            .map(
                |CompositionDto {
                     draft_id: id,
                     fields,
                 }| {
                    let (payload, merkle_text) = payload(&conn, state.files(), fields)?;
                    Ok::<_, IpcError>(Composition {
                        draft_id: id.as_deref().map(draft_id).transpose()?,
                        payload,
                        merkle_text,
                        updated_at: now_unix(),
                    })
                },
            )
            .transpose()?;
        drafts::keep_composition(&conn, composition.as_ref()).map_err(|_| IpcError::internal())
    })
    .await
}

/// What was in the composer when the app was closed, or `null` if that was nothing, or was
/// saved.
#[tauri::command]
pub async fn composition_kept(app: AppHandle) -> Result<Option<KeptCompositionDto>, IpcError> {
    with_state(&app, |_, state| {
        let conn = state.db().get().map_err(|_| IpcError::internal())?;
        drafts::kept_composition(&conn)
            .map_err(|_| IpcError::internal())?
            .map(|(kept, publication)| {
                Ok(KeptCompositionDto {
                    draft_id: kept.draft_id,
                    content: content(
                        &conn,
                        state.files(),
                        kept.payload,
                        kept.merkle_text,
                        kept.updated_at,
                        publication,
                    )?,
                })
            })
            .transpose()
    })
    .await
}

/// Delete the draft `id`.
#[tauri::command]
pub async fn draft_delete(app: AppHandle, id: String) -> Result<(), IpcError> {
    with_state(&app, move |_, state| {
        let conn = state.db().get().map_err(|_| IpcError::internal())?;
        drafts::delete(&conn, &id).map_err(|_| IpcError::internal())
    })
    .await
}

fn listed(draft: ListedDraft) -> DraftDto {
    let DraftPayload {
        files,
        merkle,
        mode,
        seal_to_self,
        recipients,
        ..
    } = draft.payload;
    let count = |of: usize| u32::try_from(of).unwrap_or(u32::MAX);
    let name = |path: String| {
        let name = Path::new(&path).file_name().unwrap_or_default();
        name.to_string_lossy().into_owned()
    };
    DraftDto {
        id: draft.id,
        kind: draft.kind,
        mode,
        seal_to_self,
        files: files.into_iter().map(name).collect(),
        leaf_count: match merkle.is_on {
            true => draft.merkle_lines.saturating_add(count(merkle.files.len())),
            false => 0,
        },
        recipient_count: count(recipients.len()),
        contacts: recipients.into_iter().filter_map(|one| one.label).collect(),
        updated_at: draft.updated_at.to_string(),
    }
}

fn kind(fields: &DraftFieldsDto) -> DraftKind {
    if fields.files.is_empty() && fields.merkle.is_on {
        DraftKind::Merkle
    } else if fields.mode.seals() {
        DraftKind::Sealed
    } else {
        DraftKind::Public
    }
}

/// The signing key of `author`: a draft is known by it on another device too. An identity
/// that went meanwhile is nobody the draft could name.
fn signing_key(conn: &Connection, author: DraftAuthorDto) -> Result<Option<String>, IpcError> {
    match author {
        DraftAuthorDto::Identity(id) => identities::get(conn, &id)
            .map(|identity| identity.map(|identity| identity.ed25519_pub))
            .map_err(|_| IpcError::internal()),
        DraftAuthorDto::Gone(key) => Ok(Some(key)),
    }
}

fn author(conn: &Connection, key: String) -> Result<DraftAuthorDto, IpcError> {
    let all = identities::list(conn).map_err(|_| IpcError::internal())?;
    let known = all.into_iter().find(|identity| identity.ed25519_pub == key);
    Ok(match known {
        Some(identity) => DraftAuthorDto::Identity(identity.id),
        None => DraftAuthorDto::Gone(key),
    })
}

/// What is written down of `fields`, and the typed lines.
fn payload(
    conn: &Connection,
    chosen: &ChosenFiles,
    fields: DraftFieldsDto,
) -> Result<(DraftPayload, String), IpcError> {
    let paths = |files: &[FileId]| {
        files
            .iter()
            .map(|file| Some(chosen.get(*file)?.path.to_str()?.to_string()))
            .collect::<Option<Vec<String>>>()
            .ok_or_else(IpcError::internal)
    };
    let batch = fields.merkle;
    let payload = DraftPayload {
        files: paths(&fields.files)?,
        merkle: DraftMerkleBatch {
            is_on: batch.is_on,
            hash_each_line: batch.hash_each_line,
            upload_manifest: batch.upload_manifest,
            files: paths(&batch.files)?,
        },
        mode: fields.mode,
        seal_to_self: fields.seal_to_self,
        recipients: fields.recipients,
        scheme_preference: fields.scheme_preference,
        sign: fields.sign,
        author: fields
            .author
            .map(|author| signing_key(conn, author))
            .transpose()?
            .flatten(),
        supersedes_tx: fields.supersedes_tx,
    };
    Ok((payload, batch.text))
}

fn content(
    conn: &Connection,
    chosen: &ChosenFiles,
    payload: DraftPayload,
    merkle_text: String,
    updated_at: i64,
    publication_id: Option<String>,
) -> Result<DraftContentDto, IpcError> {
    let mut files: Vec<ChosenFileDto> = Vec::new();
    // The user chose them when the draft was made.
    let mut admit = |paths: &[String]| {
        paths
            .iter()
            .map(|path| {
                let file = chosen.admit(Path::new(path))?;
                let id = file.id;
                if files.iter().all(|known| known.id != id) {
                    files.push(file);
                }
                Some(id)
            })
            .collect::<Option<Vec<FileId>>>()
            .ok_or_else(IpcError::internal)
    };
    let fields = DraftFieldsDto {
        files: admit(&payload.files)?,
        merkle: DraftBatchDto {
            is_on: payload.merkle.is_on,
            text: merkle_text,
            hash_each_line: payload.merkle.hash_each_line,
            upload_manifest: payload.merkle.upload_manifest,
            files: admit(&payload.merkle.files)?,
        },
        mode: payload.mode,
        seal_to_self: payload.seal_to_self,
        recipients: payload.recipients,
        scheme_preference: payload.scheme_preference,
        sign: payload.sign,
        author: payload.author.map(|key| author(conn, key)).transpose()?,
        supersedes_tx: payload.supersedes_tx,
    };
    Ok(DraftContentDto {
        fields,
        files,
        updated_at: updated_at.to_string(),
        publication_id,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures;

    #[test]
    fn a_draft_is_known_in_the_list_by_what_is_in_it() {
        let to = |label: Option<&str>| DraftRecipient {
            classical: Some("age1someone".to_string()),
            post_quantum: None,
            added: vec![],
            label: label.map(str::to_string),
            signing_key: None,
        };
        let draft = fixtures::draft("one");
        let batch = |is_on| DraftMerkleBatch {
            is_on,
            files: vec!["/c/three.pdf".to_string()],
            ..draft.payload.merkle.clone()
        };
        let with = |is_on| ListedDraft {
            id: draft.id.clone(),
            kind: draft.kind,
            payload: DraftPayload {
                files: vec!["/a/one.pdf".to_string(), "/b/two.pdf".to_string()],
                merkle: batch(is_on),
                mode: DraftMode::People,
                recipients: vec![to(Some("Someone")), to(None)],
                ..draft.payload.clone()
            },
            merkle_lines: 2,
            updated_at: 1,
        };
        assert_eq!(listed(with(false)).leaf_count, 0);
        let row = listed(with(true));
        assert_eq!(row.files, ["one.pdf", "two.pdf"]);
        assert_eq!(row.leaf_count, 3);
        assert_eq!(
            (row.recipient_count, row.contacts),
            (2, vec!["Someone".to_string()])
        );
    }

    #[test]
    fn a_draft_comes_back_as_it_was_after_the_app_was_closed() {
        let (_dir, db) = fixtures::database();
        let conn = db.get().unwrap();
        let before = ChosenFiles::default();
        let file = before.admit(Path::new("/a/one.pdf")).unwrap();
        let leaf = before.admit(Path::new("/b/two.pdf")).unwrap();
        let fields = DraftFieldsDto {
            files: vec![file.id],
            merkle: DraftBatchDto {
                is_on: false,
                text: "  a line \n\n".to_string(),
                hash_each_line: true,
                upload_manifest: false,
                files: vec![leaf.id, file.id],
            },
            mode: DraftMode::People,
            seal_to_self: true,
            recipients: vec![DraftRecipient {
                classical: Some("age1someone".to_string()),
                post_quantum: Some("age1pqc1someone".to_string()),
                added: vec![Kem::Mlkem768X25519],
                label: Some("Someone".to_string()),
                signing_key: Some("ef".repeat(32)),
            }],
            scheme_preference: Kem::X25519,
            sign: true,
            author: Some(DraftAuthorDto::Gone("ab".repeat(32))),
            supersedes_tx: Some("cd".repeat(32)),
        };
        assert_eq!(kind(&fields), DraftKind::Sealed);
        let (written, text) = payload(&conn, &before, fields.clone()).unwrap();
        let json = written.to_json().unwrap();

        // The numbers are other ones by then.
        let after = ChosenFiles::default();
        after.admit(Path::new("/c/three.pdf")).unwrap();
        let saved = DraftPayload::from_json(&json).unwrap();
        let content = content(&conn, &after, saved, text, 7, Some("made".to_string())).unwrap();
        assert_eq!(content.publication_id.as_deref(), Some("made"));
        assert_eq!(content.updated_at, "7");
        let named = |id: FileId| {
            let file = content.files.iter().find(|file| file.id == id).unwrap();
            format!("{}/{}", file.folder, file.name)
        };
        assert_eq!(content.fields.files.len(), 1);
        assert_eq!(named(content.fields.files[0]), "/a/one.pdf");
        let batch = &content.fields.merkle;
        assert_eq!(named(batch.files[0]), "/b/two.pdf");
        assert_eq!(batch.files[1], content.fields.files[0]);
        assert_eq!(content.files.len(), 2);
        let as_before = |found: &DraftFieldsDto| DraftFieldsDto {
            files: fields.files.clone(),
            merkle: DraftBatchDto {
                files: vec![leaf.id, file.id],
                ..found.merkle.clone()
            },
            ..found.clone()
        };
        assert_eq!(as_before(&content.fields), fields);
    }

    #[test]
    fn a_draft_that_was_deleted_comes_back_beside_the_one_that_took_its_place() {
        let (_dir, db) = fixtures::database();
        let conn = db.get().unwrap();
        let newer = DraftRow {
            merkle_text: "newer".to_string(),
            updated_at: 9,
            ..fixtures::draft("d")
        };
        drafts::upsert(&conn, &newer).unwrap();
        put_back(&conn, fixtures::draft("d")).unwrap();
        assert_eq!(drafts::get(&conn, "d").unwrap(), Some(newer));
        let times: Vec<i64> = drafts::list(&conn)
            .unwrap()
            .iter()
            .map(|draft| draft.updated_at)
            .collect();
        assert_eq!(times, [9, 1]);
    }

    #[test]
    fn a_draft_knows_its_author_wherever_they_are_known() {
        let ((_a, here), (_b, elsewhere)) = (fixtures::database(), fixtures::database());
        let (here, elsewhere) = (here.get().unwrap(), elsewhere.get().unwrap());
        let me = fixtures::identity([1; 32]);
        identities::reconcile(&here, std::slice::from_ref(&me)).unwrap();
        let known = DraftAuthorDto::Identity(me.identity_id.clone());
        let key = signing_key(&here, known.clone()).unwrap();
        assert_eq!(key.as_ref(), Some(&me.ed25519_pub));
        let key = key.unwrap();
        assert_eq!(author(&here, key.clone()).unwrap(), known);
        let gone = author(&elsewhere, key.clone()).unwrap();
        assert_eq!(gone, DraftAuthorDto::Gone(key.clone()));
        assert_eq!(signing_key(&elsewhere, gone).unwrap(), Some(key));
    }
}
