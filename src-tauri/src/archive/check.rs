//! Whether what is in an archive can be shown and used.
//!
//! The file is as somebody wrote it who has the passphrase, and the database in it is
//! whole. What the tables say is still to be what this app writes: a row that it could not
//! read would take the list with it that it comes into, and by then it would be among the
//! user's own.

use cardanowall::recipient::{parse_age_recipient, RecipientKem};

use super::Contents;
use crate::db::models::Contact;
use crate::db::{contacts, drafts, providers, publications, sent};
use crate::ipc::error::IpcError;
use crate::provider::{account_with, egress};
use crate::publish::{self, overview};
use crate::vault::fingerprint::fingerprint_hex;

/// Whether everything in it is.
pub(super) fn is_sound(contents: &Contents) -> bool {
    is_read(contents).unwrap_or(false)
}

fn is_read(contents: &Contents) -> Result<bool, IpcError> {
    let conn = contents.data.conn();
    let internal = |_: rusqlite::Error| IpcError::internal();
    let gateways = providers::list(conn).map_err(internal)?;
    let is_at_an_address = gateways.iter().all(|gateway| {
        egress::gateway_url_guard(&gateway.base_url).is_ok()
            && egress::normalize_base_url(&gateway.base_url) == gateway.base_url
    });
    let mut keys = contents.secrets.keys.iter().flatten();
    let are_keys_of_them = keys.all(|key| {
        gateways.iter().any(|gateway| {
            let account = account_with(&gateway.base_url, key.key.as_bytes());
            gateway.id == key.gateway && gateway.account == Some(account)
        })
    });

    let are_people = contacts::list(conn)
        .map_err(internal)?
        .iter()
        .all(is_person);
    let are_records = sent::list_all(conn).map_err(internal)?.iter().all(|row| {
        let recipients = row.recipients_json.as_deref();
        recipients.is_none_or(|json| serde_json::from_str::<Vec<String>>(json).is_ok())
    });
    drafts::list(conn).map_err(internal)?;
    for publication in publications::all(conn).map_err(internal)? {
        if !publish::is_sound(conn, &publication)? {
            return Ok(false);
        }
    }
    for publication in publications::list(conn).map_err(internal)? {
        overview::of(conn, &publication)?;
    }
    Ok(is_at_an_address && are_keys_of_them && are_people && are_records)
}

/// Whether a contact is one that the app would have taken into the address book.
fn is_person(contact: &Contact) -> bool {
    let key = &contact.ed25519_pub;
    let is_key = cardanowall::hex::decode(key).is_ok_and(|bytes| bytes.len() == 32)
        && *key == key.to_ascii_lowercase();
    let is_address = |address: &Option<String>, kem: RecipientKem| {
        address
            .as_deref()
            .is_none_or(|address| parse_age_recipient(address).is_ok_and(|one| one.kem == kem))
    };
    is_key
        && contact.fingerprint == fingerprint_hex(key)
        && is_address(&contact.x25519_recipient, RecipientKem::X25519)
        && is_address(&contact.xwing_recipient, RecipientKem::MlKem768X25519)
}
