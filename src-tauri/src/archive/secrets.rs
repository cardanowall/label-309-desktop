//! What is secret in an archive: the identities and the API keys of the gateways, as far as
//! the user wanted them in it. It comes first, as `length(4) ‖ CBOR`.

use std::io::Read;

use cardanowall::cbor::{decode_canonical_cbor, CborValue};
use zeroize::Zeroizing;

use super::ArchiveError;
use crate::vault::bundle::{self, IdentityEntry};
use crate::vault::cbor::{map, Fields, Wiped};
use crate::vault::errors::VaultError;

/// More than there ever is: a full vault is well below it.
const MAX_LEN: usize = 1024 * 1024;

/// The API key of a gateway.
pub struct GatewayKey {
    /// The id of the gateway in the archive. It is a key for the address that this one has
    /// there, and is given to no other.
    pub gateway: String,
    pub key: Zeroizing<String>,
}

impl std::fmt::Debug for GatewayKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "GatewayKey({}, <redacted>)", self.gateway)
    }
}

/// What is secret in an archive. What the user did not want in it is `None`.
#[derive(Debug, Default)]
pub struct Secrets {
    pub identities: Option<Vec<IdentityEntry>>,
    pub keys: Option<Vec<GatewayKey>>,
}

impl Secrets {
    /// The bytes that an archive from `created_at` begins with.
    pub(super) fn encode(&self, created_at: i64) -> Result<Zeroizing<Vec<u8>>, VaultError> {
        let created_at = u64::try_from(created_at).map_err(|_| VaultError::Crypto)?;
        let mut tree = Wiped(map(vec![("created_at", CborValue::Unsigned(created_at))]));
        if let CborValue::Map(entries) = &mut tree.0 {
            if let Some(identities) = &self.identities {
                let bundle = CborValue::bytes(bundle::encode(identities)?.to_vec());
                entries.push((CborValue::text("identities"), bundle));
            }
            if let Some(keys) = &self.keys {
                let keys = keys.iter().map(|key| {
                    map(vec![
                        ("gateway", CborValue::text(key.gateway.clone())),
                        ("key", CborValue::text(key.key.as_str())),
                    ])
                });
                entries.push((CborValue::text("keys"), CborValue::Array(keys.collect())));
            }
        }
        let cbor = tree.encode()?;
        let len = u32::try_from(cbor.len()).map_err(|_| VaultError::Crypto)?;
        let mut bytes = Zeroizing::new(Vec::with_capacity(4 + cbor.len()));
        bytes.extend_from_slice(&len.to_be_bytes());
        bytes.extend_from_slice(&cbor);
        Ok(bytes)
    }

    /// Read them, and when the archive was made, from its beginning.
    pub(super) fn read(plaintext: &mut impl Read) -> Result<(i64, Self), ArchiveError> {
        let damaged = |_| ArchiveError::Damaged;
        let mut len = [0; 4];
        plaintext.read_exact(&mut len).map_err(damaged)?;
        let len = u32::from_be_bytes(len) as usize;
        if len > MAX_LEN {
            return Err(ArchiveError::Damaged);
        }
        let mut cbor = Zeroizing::new(vec![0; len]);
        plaintext.read_exact(&mut cbor).map_err(damaged)?;
        let tree = decode_canonical_cbor(&cbor).map_err(|_| ArchiveError::Damaged)?;
        decode(&Wiped(tree)).map_err(|_| ArchiveError::Damaged)
    }
}

fn decode(tree: &Wiped) -> Result<(i64, Secrets), VaultError> {
    let fields = Fields::of(&tree.0, &["created_at", "identities", "keys"])?;
    let identities = match fields.optional("identities") {
        None => None,
        Some(CborValue::Bytes(bundle)) => Some(bundle::decode(bundle)?),
        Some(_) => return Err(VaultError::VaultCorrupt),
    };
    let key = |item: &CborValue| {
        let fields = Fields::of(item, &["gateway", "key"])?;
        Ok(GatewayKey {
            gateway: fields.text("gateway")?.to_string(),
            key: Zeroizing::new(fields.text("key")?.to_string()),
        })
    };
    let keys = match fields.optional("keys") {
        None => None,
        Some(_) => Some(
            fields
                .list("keys")?
                .iter()
                .map(key)
                .collect::<Result<_, VaultError>>()?,
        ),
    };
    let created_at: u64 = fields.unsigned("created_at")?;
    let created_at = i64::try_from(created_at).map_err(|_| VaultError::VaultCorrupt)?;
    Ok((created_at, Secrets { identities, keys }))
}
