//! What the user looks for in a list: a name in the address book, or the beginning of a
//! transaction hash or a signing key.

use rusqlite::Connection;

use super::contacts;

/// The shortest beginning of a hash or a key that is looked for. Fewer digits are more
/// likely a part of a name, and would be found everywhere.
const SHORTEST_HEX: usize = 4;

/// What to look for in the rows of a list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sought {
    /// The beginning of a hash or a key (lowercase hex) as a `GLOB` pattern.
    pub(super) starts: Option<String>,
    /// The signing keys of the contacts it can mean, as a JSON list.
    pub(super) keys: String,
    /// Their receiving addresses, as a JSON list.
    pub(super) addresses: String,
}

impl Sought {
    /// Read what the user typed. There is nothing to look for in an empty line.
    ///
    /// # Errors
    ///
    /// Propagates any `rusqlite` error.
    pub fn read(conn: &Connection, typed: &str) -> rusqlite::Result<Option<Self>> {
        let typed = typed.trim().to_lowercase();
        if typed.is_empty() {
            return Ok(None);
        }
        let mut keys = Vec::new();
        let mut addresses = Vec::new();
        for contact in contacts::list(conn)? {
            if contact.label.to_lowercase().contains(&typed) {
                keys.push(contact.ed25519_pub);
                addresses.extend(contact.x25519_recipient);
                addresses.extend(contact.xwing_recipient);
            }
        }
        let is_hex = typed.len() >= SHORTEST_HEX && typed.bytes().all(|b| b.is_ascii_hexdigit());
        let list = |items: &[String]| serde_json::to_string(items).unwrap_or_default();
        Ok(Some(Self {
            starts: is_hex.then(|| format!("{typed}*")),
            keys: list(&keys),
            addresses: list(&addresses),
        }))
    }
}
