//! Strict reading of the canonical CBOR that the parts of a vault are made of: a
//! map holds the keys it should and no others, each with a value of the one type it
//! may have. Whatever else is found, the vault is damaged.
//!
//! The SDK's CBOR copies what it reads and writes into buffers that are not wiped, so a
//! tree with a secret in it is held by [`Wiped`], which writes it down by itself.

use cardanowall::cbor::{encode_canonical_cbor, CborValue};
use zeroize::{Zeroize as _, Zeroizing};

use super::errors::VaultError;

/// The bytes of a map with these entries.
pub(crate) fn encode(entries: Vec<(&str, CborValue)>) -> Result<Vec<u8>, VaultError> {
    encode_canonical_cbor(&map(entries)).map_err(|_| VaultError::Crypto)
}

/// A map with these entries.
pub(crate) fn map(entries: Vec<(&str, CborValue)>) -> CborValue {
    let entry = |(key, value): (&str, CborValue)| (CborValue::text(key), value);
    CborValue::Map(entries.into_iter().map(entry).collect())
}

/// The entries of a map.
#[derive(Clone, Copy)]
pub(crate) struct Fields<'a>(&'a [(CborValue, CborValue)]);

impl<'a> Fields<'a> {
    /// `value`, if it is a map with no key but `keys`.
    pub(crate) fn of(value: &'a CborValue, keys: &[&str]) -> Result<Self, VaultError> {
        let CborValue::Map(entries) = value else {
            return Err(VaultError::VaultCorrupt);
        };
        let known =
            |key: &CborValue| matches!(key, CborValue::Text(key) if keys.contains(&key.as_str()));
        if !entries.iter().all(|(key, _)| known(key)) {
            return Err(VaultError::VaultCorrupt);
        }
        Ok(Self(entries))
    }

    /// The value under `key`, if there is one.
    pub(crate) fn optional(self, key: &str) -> Option<&'a CborValue> {
        self.0
            .iter()
            .find(|(k, _)| matches!(k, CborValue::Text(k) if k == key))
            .map(|(_, value)| value)
    }

    fn get(self, key: &str) -> Result<&'a CborValue, VaultError> {
        self.optional(key).ok_or(VaultError::VaultCorrupt)
    }

    pub(crate) fn text(self, key: &str) -> Result<&'a str, VaultError> {
        match self.get(key)? {
            CborValue::Text(text) => Ok(text),
            _ => Err(VaultError::VaultCorrupt),
        }
    }

    pub(crate) fn array<const N: usize>(self, key: &str) -> Result<&'a [u8; N], VaultError> {
        match self.get(key)? {
            CborValue::Bytes(bytes) => bytes
                .as_slice()
                .try_into()
                .map_err(|_| VaultError::VaultCorrupt),
            _ => Err(VaultError::VaultCorrupt),
        }
    }

    pub(crate) fn unsigned<T: TryFrom<u64>>(self, key: &str) -> Result<T, VaultError> {
        match self.get(key)? {
            CborValue::Unsigned(n) => T::try_from(*n).map_err(|_| VaultError::VaultCorrupt),
            _ => Err(VaultError::VaultCorrupt),
        }
    }

    pub(crate) fn boolean(self, key: &str) -> Result<bool, VaultError> {
        match self.get(key)? {
            CborValue::Bool(value) => Ok(*value),
            _ => Err(VaultError::VaultCorrupt),
        }
    }

    pub(crate) fn list(self, key: &str) -> Result<&'a [CborValue], VaultError> {
        match self.get(key)? {
            CborValue::Array(items) => Ok(items),
            _ => Err(VaultError::VaultCorrupt),
        }
    }
}

/// What no text may begin with.
pub(crate) const BYTE_ORDER_MARK: char = '\u{feff}';

/// Holds a CBOR tree with secrets in it, and wipes every byte string and text of it
/// when it goes, whichever way that happens: the SDK's tree does not do that itself.
pub(crate) struct Wiped(pub(crate) CborValue);

impl Wiped {
    /// The canonical encoding, as the SDK has it, in a buffer that never moves: one that
    /// grows leaves behind what it had in it.
    pub(crate) fn encode(&self) -> Result<Zeroizing<Vec<u8>>, VaultError> {
        let mut bytes = Zeroizing::new(Vec::with_capacity(len_of(&self.0)));
        write(&self.0, &mut bytes)?;
        Ok(bytes)
    }
}

/// How many bytes [`write`] writes.
fn len_of(value: &CborValue) -> usize {
    match value {
        CborValue::Unsigned(n) => head_len(*n),
        CborValue::Negative(_) | CborValue::Bool(_) | CborValue::Null => 1,
        CborValue::Bytes(bytes) => head_len(bytes.len() as u64) + bytes.len(),
        CborValue::Text(text) => head_len(text.len() as u64) + text.len(),
        CborValue::Array(items) => {
            head_len(items.len() as u64) + items.iter().map(len_of).sum::<usize>()
        }
        CborValue::Map(entries) => {
            let entry = |(key, value): &(CborValue, CborValue)| len_of(key) + len_of(value);
            head_len(entries.len() as u64) + entries.iter().map(entry).sum::<usize>()
        }
    }
}

fn head_len(n: u64) -> usize {
    match n {
        0..=23 => 1,
        24..=0xff => 2,
        0x100..=0xffff => 3,
        0x1_0000..=0xffff_ffff => 5,
        _ => 9,
    }
}

/// The type of an item and the number that comes with it, in as few bytes as it takes.
fn write_head(kind: u8, n: u64, out: &mut Vec<u8>) {
    let kind = kind << 5;
    let bytes = n.to_be_bytes();
    match head_len(n) {
        1 => out.push(kind | bytes[7]),
        2 => out.extend_from_slice(&[kind | 24, bytes[7]]),
        3 => {
            out.push(kind | 25);
            out.extend_from_slice(&bytes[6..]);
        }
        5 => {
            out.push(kind | 26);
            out.extend_from_slice(&bytes[4..]);
        }
        _ => {
            out.push(kind | 27);
            out.extend_from_slice(&bytes);
        }
    }
}

fn write(value: &CborValue, out: &mut Vec<u8>) -> Result<(), VaultError> {
    match value {
        CborValue::Unsigned(n) => write_head(0, *n, out),
        CborValue::Bytes(bytes) => {
            write_head(2, bytes.len() as u64, out);
            out.extend_from_slice(bytes);
        }
        // No decoder of canonical CBOR takes it back.
        CborValue::Text(text) if text.starts_with(BYTE_ORDER_MARK) => {
            return Err(VaultError::Crypto);
        }
        CborValue::Text(text) => {
            write_head(3, text.len() as u64, out);
            out.extend_from_slice(text.as_bytes());
        }
        CborValue::Array(items) => {
            write_head(4, items.len() as u64, out);
            for item in items {
                write(item, out)?;
            }
        }
        CborValue::Map(entries) => {
            write_head(5, entries.len() as u64, out);
            // The names of the fields say nothing, and are in the order of their encoding.
            let mut entries: Vec<_> = entries
                .iter()
                .map(|(key, value)| match key {
                    CborValue::Text(key) => Ok((key.len(), key.as_str(), value)),
                    _ => Err(VaultError::Crypto),
                })
                .collect::<Result<_, _>>()?;
            entries.sort_unstable_by_key(|(len, key, _)| (*len, *key));
            for (_, key, value) in entries {
                write_head(3, key.len() as u64, out);
                out.extend_from_slice(key.as_bytes());
                write(value, out)?;
            }
        }
        CborValue::Bool(value) => out.push(0xf4 | u8::from(*value)),
        CborValue::Null => out.push(0xf6),
        // There is none in anything the vault or an archive has.
        CborValue::Negative(_) => return Err(VaultError::Crypto),
    }
    Ok(())
}

impl Drop for Wiped {
    fn drop(&mut self) {
        wipe(&mut self.0);
    }
}

fn wipe(value: &mut CborValue) {
    match value {
        CborValue::Bytes(bytes) => bytes.zeroize(),
        CborValue::Text(text) => text.zeroize(),
        CborValue::Array(items) => items.iter_mut().for_each(wipe),
        CborValue::Map(entries) => {
            for (key, value) in entries {
                wipe(key);
                wipe(value);
            }
        }
        CborValue::Unsigned(_) | CborValue::Negative(_) | CborValue::Bool(_) | CborValue::Null => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_secret_is_written_as_the_sdk_writes_it_and_the_buffer_never_moves() {
        let long = |len: usize| CborValue::bytes(vec![7; len]);
        let numbers = [
            0,
            23,
            24,
            255,
            256,
            65_535,
            65_536,
            u64::from(u32::MAX),
            u64::MAX,
        ];
        let numbers = numbers.map(CborValue::Unsigned).to_vec();
        let tree = map(vec![
            ("numbers", CborValue::Array(numbers)),
            ("b", long(0)),
            ("aa", long(300)),
            ("ab", long(70_000)),
            ("text", CborValue::text("ключ")),
            (
                "flags",
                CborValue::Array(vec![CborValue::Bool(true), CborValue::Bool(false)]),
            ),
            ("nothing", CborValue::Null),
            ("empty", map(vec![])),
        ]);
        let expected = encode_canonical_cbor(&tree).unwrap();
        let tree = Wiped(tree);
        assert_eq!(len_of(&tree.0), expected.len());
        assert_eq!(*tree.encode().unwrap(), expected);
    }
}
