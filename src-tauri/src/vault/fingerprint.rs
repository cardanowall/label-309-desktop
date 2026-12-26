//! The KEM-agnostic identity fingerprint — a pure UI projection, byte-identical
//! to the web's frozen "fingerprint mosaic".
//!
//! This does **not** hash. It runs two FNV-1a-like 32-bit accumulators directly
//! over the ASCII characters of the lowercase-hex string of a public key. The
//! algorithm is a cross-surface correctness contract: the same public-key hex
//! must render the identical avatar here and in every other Label 309 surface,
//! so the port is exact — signed 32-bit wrapping arithmetic throughout, and an
//! **arithmetic** right shift (`i32 >> 3`), which diverges from a logical shift
//! on the sign bit.
//!
//! The fingerprint *string* is simply the Ed25519 pubkey hex (the signing-identity
//! avatar input). [`hue_from_key`] and
//! [`cell_mask_from_key`] are the two projection functions the mosaic consumes;
//! they exist here so the desktop core can pin them against the same vectors the
//! web component freezes.

/// The number of unique cells in the mosaic (the left 3 columns of a 5×5 grid,
/// mirrored at render time).
pub const CELL_COUNT: usize = 15;

/// The KEM-agnostic fingerprint string: the input hex itself.
///
/// The fingerprint is a projection input, not a derived digest: every surface derives
/// hue and mask from the Ed25519 pubkey hex.
#[must_use]
pub fn fingerprint_hex(ed25519_pub_hex: &str) -> String {
    ed25519_pub_hex.to_string()
}

/// `hueFromKey(hex) -> 0..360`. Iterates the ASCII bytes of the hex string into
/// a signed 32-bit accumulator with wrapping `*31 + c`, then maps to a hue.
#[must_use]
pub fn hue_from_key(hex: &str) -> u16 {
    let mut h: i32 = 0;
    for c in hex.bytes() {
        h = h.wrapping_mul(31).wrapping_add(i32::from(c));
    }
    // `i32::MIN.abs()` would overflow; `unsigned_abs` is the guarded form, and an
    // empty input leaves `h = 0 -> hue 0`.
    (h.unsigned_abs() as u64 % 360) as u16
}

/// `cellMaskFromKey(hex) -> [bool; 15]`. An empty input is an all-off mask.
#[must_use]
pub fn cell_mask_from_key(hex: &str) -> [bool; CELL_COUNT] {
    let mut mask = [false; CELL_COUNT];
    let bytes = hex.as_bytes();
    if bytes.is_empty() {
        return mask;
    }
    let mut h: i32 = 0;
    for (i, slot) in mask.iter_mut().enumerate() {
        let c = bytes[i % bytes.len()];
        h = h.wrapping_mul(31).wrapping_add(i32::from(c));
        // ARITHMETIC right shift (sign-propagating), matching the web's `h >> 3`.
        *slot = ((h >> 3) & 1) == 1;
    }
    mask
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The pinned cross-implementation vectors — these must match the frozen web
    /// vectors exactly, or the avatar diverges between surfaces. This guards the
    /// i32-wrapping / arithmetic-shift port.
    #[test]
    fn matches_pinned_web_vectors() {
        struct V {
            hex: &'static str,
            hue: u16,
            mask: [bool; 15],
        }
        const T: bool = true;
        const F: bool = false;
        let vectors = [
            V {
                hex: "3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c",
                hue: 319,
                mask: [F, F, F, T, F, F, F, F, F, F, T, F, F, F, T],
            },
            V {
                hex: "deadbeef",
                hue: 288,
                mask: [F, F, F, F, T, F, T, T, T, T, T, T, F, T, F],
            },
            V {
                hex: "0000000000000000000000000000000000000000000000000000000000000000",
                hue: 112,
                mask: [F; 15],
            },
            V {
                hex: "ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff",
                hue: 200,
                mask: [F; 15],
            },
            V {
                hex: "",
                hue: 0,
                mask: [F; 15],
            },
        ];
        for v in vectors {
            assert_eq!(hue_from_key(v.hex), v.hue, "hue mismatch for {:?}", v.hex);
            assert_eq!(
                cell_mask_from_key(v.hex),
                v.mask,
                "mask mismatch for {:?}",
                v.hex
            );
        }
    }
}
