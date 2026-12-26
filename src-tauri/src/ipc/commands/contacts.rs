//! Contacts commands: the address book keyed by the correspondent's Ed25519
//! signing key.
//!
//! Contacts are PUBLIC local address-book data — no secret material, no unlock
//! required. Two correctness postures:
//!
//! 1. **The fingerprint IS the signing key.** The stored `fingerprint` is the
//!    Ed25519 public-key hex itself (the app's cross-surface contract:
//!    [`crate::vault::fingerprint::fingerprint_hex`] returns its input unchanged,
//!    and the mosaic re-derives hue/mask from it). It is NOT a digest of the key —
//!    so a contact and an identity with the same signing key render the identical
//!    avatar.
//! 2. **A receive address is structurally validated, never protocol-bound.** A
//!    pasted `age1…` / `age1pqc1…` recipient is parsed to confirm it is a
//!    well-formed key of the claimed KEM, but the signing-key ↔ address pairing is
//!    a USER assertion (`verified_via`), surfaced as such — never cryptographically
//!    proven.

use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use specta::Type;
use tauri::AppHandle;

use cardanowall::recipient::{parse_age_recipient, RecipientKem};

use crate::clock::now_unix;
use crate::db::contacts;
use crate::db::models::Contact;
use crate::ipc::commands::inbox::announce_change;
use crate::ipc::commands::with_state;
use crate::ipc::error::IpcError;
use crate::vault::fingerprint::fingerprint_hex;

/// One address-book entry for the renderer. Public data only — no secret material.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct ContactDto {
    /// The correspondent's Ed25519 signing key (lowercase hex; the natural key).
    pub ed25519_pub: String,
    /// Display label.
    pub label: String,
    /// The fingerprint — the Ed25519 pubkey hex itself (the mosaic re-derives from
    /// it), NOT a digest.
    pub fingerprint: String,
    /// The vouched classical `age1…` receive address, when known.
    pub x25519_recipient: Option<String>,
    /// The vouched hybrid `age1pqc1…` receive address, when known.
    pub xwing_recipient: Option<String>,
    /// The provenance string for the pairing the user vouched (e.g. `manual`,
    /// `in_person`), when set.
    pub verified_via: Option<String>,
    /// When the pairing was vouched (unix seconds, decimal string), when set. A
    /// string because the bindings forbid `i64`/`u64` to avoid precision loss.
    pub verified_at: Option<String>,
    /// Free-form notes.
    pub notes: Option<String>,
    /// When the contact was added (unix seconds, decimal string).
    pub added_at: String,
}

impl From<Contact> for ContactDto {
    fn from(c: Contact) -> Self {
        Self {
            ed25519_pub: c.ed25519_pub,
            label: c.label,
            fingerprint: c.fingerprint,
            x25519_recipient: c.x25519_recipient,
            xwing_recipient: c.xwing_recipient,
            verified_via: c.verified_via,
            verified_at: c.verified_at.map(|v| v.to_string()),
            notes: c.notes,
            added_at: c.added_at.to_string(),
        }
    }
}

/// The renderer-supplied input to add or update a contact. Carries no secret
/// material and no derived fields — the fingerprint and timestamps are computed
/// core-side.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Type)]
pub struct ContactInput {
    /// The correspondent's Ed25519 signing key (hex; normalized to lowercase).
    pub ed25519_pub: String,
    /// Display label.
    pub label: String,
    /// The classical `age1…` receive address to vouch, when known.
    pub x25519_recipient: Option<String>,
    /// The hybrid `age1pqc1…` receive address to vouch, when known.
    pub xwing_recipient: Option<String>,
    /// The provenance string for the pairing (e.g. `manual`, `in_person`), when
    /// the user is asserting a verification.
    pub verified_via: Option<String>,
    /// When that was (unix seconds, decimal string), for a contact that is put back as it
    /// was. Without it, it is now.
    pub verified_at: Option<String>,
    /// Free-form notes.
    pub notes: Option<String>,
}

/// A field of a contact that the core checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum ContactField {
    /// The signing key.
    SigningKey,
    /// The classical receive address.
    ClassicalAddress,
    /// The post-quantum receive address.
    PqAddress,
}

/// What came of saving a contact.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ContactAnswer {
    /// It is saved.
    Saved {
        /// As it is now.
        contact: ContactDto,
    },
    /// Nothing is saved: there is a contact with this signing key already.
    Exists {
        /// That contact.
        contact: ContactDto,
    },
    /// Nothing is saved: a field has something that cannot be in it.
    Invalid {
        /// The first such field.
        field: ContactField,
    },
}

/// List every contact, by label then key.
#[tauri::command]
pub async fn list_contacts(app: AppHandle) -> Result<Vec<ContactDto>, IpcError> {
    with_state(&app, move |_, state| {
        let conn = state.db().get().map_err(|_| IpcError::internal())?;
        let rows = crate::db::contacts::list(&conn).map_err(|_| IpcError::internal())?;
        Ok(rows.into_iter().map(ContactDto::from).collect())
    })
    .await
}

/// Add a contact. One that is there already stays as it is.
#[tauri::command]
pub async fn add_contact(app: AppHandle, input: ContactInput) -> Result<ContactAnswer, IpcError> {
    with_state(&app, move |app, state| {
        let conn = state.db().get().map_err(|_| IpcError::internal())?;
        let answer = save(&conn, input, Saving::New, now_unix())?;
        announce_if_saved(app, &answer);
        Ok(answer)
    })
    .await
}

/// Change the contact that has this signing key.
#[tauri::command]
pub async fn change_contact(
    app: AppHandle,
    input: ContactInput,
) -> Result<ContactAnswer, IpcError> {
    with_state(&app, move |app, state| {
        let conn = state.db().get().map_err(|_| IpcError::internal())?;
        let answer = save(&conn, input, Saving::Change, now_unix())?;
        announce_if_saved(app, &answer);
        Ok(answer)
    })
    .await
}

fn announce_if_saved(app: &AppHandle, answer: &ContactAnswer) {
    if matches!(answer, ContactAnswer::Saved { .. }) {
        announce_change(app);
    }
}

/// Whether a contact is added, or changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Saving {
    New,
    Change,
}

fn save(
    conn: &Connection,
    input: ContactInput,
    saving: Saving,
    now: i64,
) -> Result<ContactAnswer, IpcError> {
    let mut contact = match build_contact(input, now) {
        Ok(contact) => contact,
        Err(field) => return Ok(ContactAnswer::Invalid { field }),
    };
    let stored = |key: &str| -> Result<Option<Contact>, IpcError> {
        contacts::get(conn, key).map_err(|_| IpcError::internal())
    };
    match saving {
        Saving::New => {
            if !contacts::insert(conn, &contact).map_err(|_| IpcError::internal())? {
                let known = stored(&contact.ed25519_pub)?.ok_or_else(IpcError::internal)?;
                return Ok(ContactAnswer::Exists {
                    contact: known.into(),
                });
            }
        }
        Saving::Change => {
            if let Some(known) = stored(&contact.ed25519_pub)? {
                if vouches_for_the_same(&known, &contact) {
                    contact.verified_at = known.verified_at;
                }
            }
            contacts::upsert(conn, &contact).map_err(|_| IpcError::internal())?;
        }
    }
    let saved = stored(&contact.ed25519_pub)?.ok_or_else(IpcError::internal)?;
    Ok(ContactAnswer::Saved {
        contact: saved.into(),
    })
}

/// Whether what the user made sure of is no more than what they had made sure of before,
/// and in the same way: then it is no newer than that.
fn vouches_for_the_same(known: &Contact, changed: &Contact) -> bool {
    let is_no_other =
        |known: &Option<String>, changed: &Option<String>| changed.is_none() || known == changed;
    known.verified_via == changed.verified_via
        && is_no_other(&known.x25519_recipient, &changed.x25519_recipient)
        && is_no_other(&known.xwing_recipient, &changed.xwing_recipient)
}

/// Validate and normalize a [`ContactInput`] into the [`Contact`] row to persist, or say
/// which field is wrong.
///
/// Pure (no DB), so the validation + the fingerprint contract are testable
/// directly. Requires a 64-hex signing key; validates each present receive address
/// as a well-formed recipient of its claimed KEM; sets `fingerprint` to the
/// signing-key hex itself (NOT a digest); and stamps `verified_at` when
/// `verified_via` is present.
fn build_contact(input: ContactInput, now: i64) -> Result<Contact, ContactField> {
    // The signing key is the natural key; normalize to lowercase and require a
    // full 64-hex Ed25519 public key.
    let ed25519_pub = input.ed25519_pub.trim().to_ascii_lowercase();
    if ed25519_pub.len() != 64 || !ed25519_pub.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(ContactField::SigningKey);
    }

    // Validate each present receive address structurally AND against its claimed
    // KEM: an `age1…` recipient must parse as X25519, an `age1pqc1…` recipient as
    // X-Wing. A malformed string, or one whose KEM does not match the slot it was
    // pasted into (e.g. an X-Wing string in the classical field), is rejected — the
    // binding to the signing key is a user assertion, but the address itself must
    // be a real key of the right kind.
    let x25519_recipient = normalize_opt(input.x25519_recipient);
    if !is_recipient_of(x25519_recipient.as_deref(), RecipientKem::X25519) {
        return Err(ContactField::ClassicalAddress);
    }
    let xwing_recipient = normalize_opt(input.xwing_recipient);
    if !is_recipient_of(xwing_recipient.as_deref(), RecipientKem::MlKem768X25519) {
        return Err(ContactField::PqAddress);
    }

    // The fingerprint is the signing-key hex itself (NOT a digest) — the
    // cross-surface contract the mosaic depends on.
    let fingerprint = fingerprint_hex(&ed25519_pub);

    // A verification provenance implies a verification time; without it there is no
    // vouched-at instant.
    let verified_at = input.verified_via.as_ref().map(|_| {
        input
            .verified_at
            .and_then(|at| at.parse().ok())
            .unwrap_or(now)
    });

    Ok(Contact {
        ed25519_pub,
        label: input.label,
        fingerprint,
        x25519_recipient,
        xwing_recipient,
        verified_via: input.verified_via,
        verified_at,
        notes: input.notes,
        added_at: now,
    })
}

/// Delete a contact by signing key. Also clears the cached sender label on any
/// inbox match from that signer (handled in the DAO).
#[tauri::command]
pub async fn delete_contact(app: AppHandle, ed25519_pub: String) -> Result<(), IpcError> {
    with_state(&app, move |app, state| {
        let conn = state.db().get().map_err(|_| IpcError::internal())?;
        crate::db::contacts::delete(&conn, &ed25519_pub).map_err(|_| IpcError::internal())?;
        announce_change(app);
        Ok(())
    })
    .await
}

// --- helpers ---------------------------------------------------------------

/// Whether an optional receive address, when present, parses as a well-formed recipient
/// of the expected KEM.
///
/// `None` is fine (the address is simply not set). A present address must parse
/// AND its inferred KEM must equal `expected`, so a string pasted into the wrong
/// slot (an X-Wing recipient under the classical field, or vice versa) is rejected
/// rather than silently stored under the wrong key kind.
fn is_recipient_of(recipient: Option<&str>, expected: RecipientKem) -> bool {
    recipient.is_none_or(|raw| parse_age_recipient(raw).is_ok_and(|parsed| parsed.kem == expected))
}

/// Trim an optional string, collapsing an empty result to `None` so a blank field
/// is stored as absent rather than as an empty string.
fn normalize_opt(value: Option<String>) -> Option<String> {
    value
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use cardanowall::recipient::bech32_encode_no_limit;
    use cardanowall::seed_derive::{derive_mlkem768x25519_keypair, derive_x25519_keypair};

    /// A real `age1…` (X25519) recipient string derived from a fixed seed.
    fn x25519_recipient() -> String {
        let kp = derive_x25519_keypair(&[7u8; 32]).expect("x25519");
        bech32_encode_no_limit("age", &kp.public_key).expect("encode age recipient")
    }

    /// A real `age1pqc1…` (X-Wing) recipient string derived from a fixed seed.
    fn xwing_recipient() -> String {
        let kp = derive_mlkem768x25519_keypair(&[8u8; 32]).expect("xwing");
        bech32_encode_no_limit("age1pqc", &kp.public_key).expect("encode age1pqc recipient")
    }

    #[test]
    fn normalize_opt_blanks_to_none() {
        assert_eq!(
            normalize_opt(Some("  hi  ".to_string())),
            Some("hi".to_string())
        );
        assert_eq!(normalize_opt(Some("   ".to_string())), None);
        assert_eq!(normalize_opt(None), None);
    }

    /// A real 64-hex Ed25519 signing key derived from a fixed seed.
    fn signing_key_hex() -> String {
        let kp = cardanowall::seed_derive::derive_ed25519_keypair(&[0x5a; 32]).expect("ed25519");
        cardanowall::hex::encode(&kp.public_key)
    }

    fn input(ed25519_pub: &str) -> ContactInput {
        ContactInput {
            ed25519_pub: ed25519_pub.to_string(),
            label: "Alice".to_string(),
            x25519_recipient: None,
            xwing_recipient: None,
            verified_via: None,
            verified_at: None,
            notes: None,
        }
    }

    #[test]
    fn the_fingerprint_of_a_contact_is_its_signing_key_in_lowercase() {
        // So a contact and an identity with the same key render the identical mosaic.
        let key = signing_key_hex();
        let contact = build_contact(input(&key.to_uppercase()), 1).unwrap();
        assert_eq!(contact.ed25519_pub, key);
        assert_eq!(contact.fingerprint, key);
    }

    #[test]
    fn the_field_that_is_wrong_is_named() {
        let key = signing_key_hex();
        for wrong in ["abc", &"z".repeat(64), &key[1..]] {
            assert_eq!(
                build_contact(input(wrong), 1),
                Err(ContactField::SigningKey),
                "{wrong}"
            );
        }
        let with = |classical: &str, pq: &str| ContactInput {
            x25519_recipient: Some(classical.to_string()),
            xwing_recipient: Some(pq.to_string()),
            ..input(&key)
        };
        let (classical, pq) = (x25519_recipient(), xwing_recipient());
        let good = build_contact(with(&format!(" {classical} "), &pq), 1).unwrap();
        assert_eq!(good.x25519_recipient, Some(classical.clone()));
        assert_eq!(good.xwing_recipient, Some(pq.clone()));
        for (one, other, field) in [
            (pq.as_str(), "", ContactField::ClassicalAddress),
            ("age1abc", "", ContactField::ClassicalAddress),
            ("", classical.as_str(), ContactField::PqAddress),
            (&classical, "age1pqc1", ContactField::PqAddress),
        ] {
            assert_eq!(
                build_contact(with(one, other), 1),
                Err(field),
                "{one} {other}"
            );
        }
    }

    #[test]
    fn adding_a_contact_that_is_there_changes_nothing_of_it() {
        let (_dir, db) = crate::fixtures::database();
        let conn = db.get().unwrap();
        let key = signing_key_hex();
        let known = ContactInput {
            x25519_recipient: Some(x25519_recipient()),
            notes: Some("Notary".into()),
            ..input(&key)
        };
        let ContactAnswer::Saved { contact } = save(&conn, known, Saving::New, 10).unwrap() else {
            panic!("not saved");
        };
        let again = ContactInput {
            label: "Someone".into(),
            ..input(&key.to_uppercase())
        };
        let answer = save(&conn, again, Saving::New, 20).unwrap();
        assert_eq!(answer, ContactAnswer::Exists { contact });
        let stored = contacts::get(&conn, &key).unwrap().unwrap();
        assert_eq!(stored.label, "Alice");
        assert_eq!(stored.notes.as_deref(), Some("Notary"));
    }

    #[test]
    fn a_check_is_as_old_as_what_was_checked() {
        let (_dir, db) = crate::fixtures::database();
        let conn = db.get().unwrap();
        let checked = ContactInput {
            x25519_recipient: Some(x25519_recipient()),
            verified_via: Some("in_person".into()),
            ..input(&signing_key_hex())
        };
        let checked_at = |input: &ContactInput, saving, now| {
            let ContactAnswer::Saved { contact } = save(&conn, input.clone(), saving, now).unwrap()
            else {
                panic!("not saved");
            };
            contact.verified_at
        };
        let at = |time: &str| Some(time.to_string());
        assert_eq!(checked_at(&checked, Saving::New, 10), at("10"));
        // Another note and one address less say nothing of the key.
        let other_note = ContactInput {
            notes: Some("Notary".into()),
            ..checked.clone()
        };
        assert_eq!(checked_at(&other_note, Saving::Change, 20), at("10"));
        // Another address was checked now, for the user says so.
        let other_address = ContactInput {
            xwing_recipient: Some(xwing_recipient()),
            ..checked.clone()
        };
        assert_eq!(checked_at(&other_address, Saving::Change, 30), at("30"));
        assert_eq!(checked_at(&checked, Saving::Change, 40), at("30"));
        let not_checked = ContactInput {
            verified_via: None,
            ..checked.clone()
        };
        assert_eq!(checked_at(&not_checked, Saving::Change, 50), None);

        // One that was deleted by mistake is put back as it was.
        contacts::delete(&conn, &checked.ed25519_pub).unwrap();
        let put_back = ContactInput {
            verified_at: at("30"),
            ..checked
        };
        assert_eq!(checked_at(&put_back, Saving::New, 60), at("30"));
    }
}
