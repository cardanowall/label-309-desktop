//! Secret-bearing in-memory types — the construction-level half of the secret
//! boundary.
//!
//! The whole point of this module is what these types **do not** implement.
//! Every value the IPC layer can return to the webview must be
//! [`serde::Serialize`] + [`specta::Type`]: that is exactly what
//! `#[tauri::command]` and the `collect_commands!` registration require of a
//! command's return type.
//! So the secret types here are deliberately built **without** any `Serialize`,
//! `Deserialize`, or `specta::Type` derive. A command that tried to return one
//! (or return a struct that transitively contains one) would simply fail to
//! compile — the IPC layer physically cannot marshal these bytes across the
//! boundary into the renderer. All command return types are therefore public
//! DTOs holding only non-secret data; secrets stay in core memory, in these
//! zeroizing wrappers, and reach the network never and the webview never.
//!
//! This is the load-bearing invariant, restated precisely:
//!
//! > Secret types are intentionally non-`Serialize` / non-`specta::Type`, so the
//! > IPC layer cannot marshal them to the webview; every command return type is
//! > a public DTO.
//!
//! There is one deliberate exception, and it is not made of these types: the user has
//! to be able to see a seed to write it down. The two commands that show one copy it
//! into a DTO of its own, after the passphrase and a native confirmation, or while the
//! identity is only being created.

use serde::Deserialize;
use zeroize::{Zeroize, ZeroizeOnDrop};

/// A secret string **arriving** from the webview as a command argument — a
/// passphrase, or seed-import text.
///
/// This is the input-side mirror of [`SecretSeed`]. It derives
/// [`serde::Deserialize`] (so a command can accept it) and [`specta::Type`]
/// (rendering as a plain TypeScript `string` in the bindings), but **not**
/// [`serde::Serialize`] — so a command can never echo it back out, and a DTO
/// that embedded one would fail to compile. It wipes its backing `String` on
/// drop and redacts its [`std::fmt::Debug`], so the core-side lifetime of the
/// secret is minimised and a stray debug print cannot leak it.
///
/// **Honest limitation:** the renderer's JS string and serde's transient
/// allocation for the value exist before it reaches this newtype and are outside
/// the core's zeroizing reach. `SecretInput` does not claim the value was never
/// duplicated upstream; it owns the core-side copy, never re-serializes it, and
/// wipes it on drop.
// No `Clone`: a secret input is consumed where it arrives (moved into the
// blocking KDF closure, borrowed for a single derivation) and never duplicated.
// Cloning would multiply the core-side copies this type exists to minimise.
#[derive(Deserialize, specta::Type)]
#[serde(transparent)]
pub struct SecretInput(String);

impl SecretInput {
    /// Wrap an owned secret string (test/helper construction).
    #[must_use]
    pub fn new(value: String) -> Self {
        Self(value)
    }

    /// Borrow the secret for a local cryptographic step (KDF, seed parse). The
    /// borrow never crosses the IPC or network boundary.
    #[must_use]
    pub fn expose(&self) -> &str {
        &self.0
    }
}

// Manual `ZeroizeOnDrop`: a derived impl over `String` would require the field
// to be `Zeroize`, which it is via the `alloc` feature, but spelling the drop
// out keeps the wipe explicit and independent of the derive's field bounds.
impl zeroize::Zeroize for SecretInput {
    fn zeroize(&mut self) {
        self.0.zeroize();
    }
}

impl Drop for SecretInput {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

impl std::fmt::Debug for SecretInput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SecretInput(***)")
    }
}

/// A 32-byte identity master seed held in core memory.
///
/// Mirrors the seed the SDK derives every identity key from (Ed25519 signing,
/// X25519 + X-Wing receive). It wipes on drop and its [`std::fmt::Debug`] impl
/// redacts the bytes, so neither a drop-leak nor an accidental debug print can
/// expose it. It has no `Serialize`/`Type` derive on purpose — see the module
/// docs — so it can never be a command return value.
#[derive(Clone, Zeroize, ZeroizeOnDrop)]
pub struct SecretSeed([u8; 32]);

impl SecretSeed {
    /// Wrap raw seed bytes already held in core memory.
    #[must_use]
    pub fn new(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    /// Borrow the raw bytes for a local cryptographic operation.
    ///
    /// The borrow never crosses the IPC or network boundary; it feeds the SDK's
    /// in-process derivation/signing/decrypt routines and nothing else.
    #[must_use]
    pub fn expose(&self) -> &[u8; 32] {
        &self.0
    }
}

impl std::fmt::Debug for SecretSeed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SecretSeed(<redacted>)")
    }
}

/// The placeholder a redacted secret run collapses to in a log or panic line.
const REDACTED: &str = "«redacted»";

/// The minimum length of an undelimited hex/base64 run that is masked on sight.
/// A 64-hex transaction hash (and anything longer) is caught; masking a bare tx
/// hash is an accepted over-redaction, far cheaper than ever spilling a wrapped
/// key, a content-encryption key, or a ciphertext digest.
const LONG_RUN_MIN: usize = 44;

/// Mask secret-shaped substrings in a message bound for a log line or a panic
/// output, returning the scrubbed copy.
///
/// This is a defence-in-depth leakage backstop, not a parser. It collapses any
/// run that looks like a seed backup (`L309-SEED…`), an age / age-PQ recipient
/// (`age1…` / `age1pqc…`), or a long undelimited hex/base64 blob (a wrapped key,
/// a content digest, a transaction hash) to a fixed placeholder, so a stray
/// `eprintln!` or a panic payload cannot spill one verbatim. It deliberately errs
/// toward over-masking (a very long hyphen/underscore-joined token, or a
/// tx-hash-length hex, is masked) because for a secret-hygiene control the safe
/// direction is to redact too much rather than too little. Ordinary prose — words
/// separated by spaces and punctuation — is returned untouched.
///
/// The primary defence against logging *plaintext* (a decrypted filename or
/// content) is the log-site convention that never formats it in the first place;
/// this function is the shape-based net beneath that convention.
#[must_use]
pub fn redact_log(msg: &str) -> String {
    let mut out = String::with_capacity(msg.len());
    let mut run = String::new();
    for ch in msg.chars() {
        if is_token_char(ch) {
            run.push(ch);
        } else {
            flush_run(&mut run, &mut out);
            out.push(ch);
        }
    }
    flush_run(&mut run, &mut out);
    out
}

/// Emit a completed token run to `out`, masking it if it matches a secret shape.
fn flush_run(run: &mut String, out: &mut String) {
    if run.is_empty() {
        return;
    }
    if is_secret_run(run) {
        out.push_str(REDACTED);
    } else {
        out.push_str(run);
    }
    run.clear();
}

/// Whether `ch` can be part of a secret-shaped token: the bech32 / hex / base64 /
/// base64url alphabets, plus the `-` that the seed-backup HRP (`l309-seed-`)
/// carries, so a whole `L309-SEED-1…` string is one run rather than three.
fn is_token_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || matches!(ch, '+' | '/' | '=' | '_' | '-')
}

/// Whether a maximal token run matches one of the secret shapes.
fn is_secret_run(run: &str) -> bool {
    let lower = run.to_ascii_lowercase();
    // A seed backup or an age / age-PQ recipient is masked at any length — its
    // prefix is the tell, and `age1pqc…` is covered by the `age1` prefix.
    if lower.starts_with("l309-seed") || lower.starts_with("age1") {
        return true;
    }
    // Otherwise mask only a long undelimited run: the shape of a wrapped key, a
    // content digest, or a transaction hash.
    run.len() >= LONG_RUN_MIN
}

/// `SecretInput` is deliberately not `Serialize`, so no command can return it
/// and no DTO can embed it. This doc-test is expected to **fail to compile** —
/// it is the executable proof of that compile-time wall.
///
/// ```compile_fail
/// fn assert_serialize<T: serde::Serialize>() {}
/// assert_serialize::<cardanowall_desktop_lib::secret::SecretInput>();
/// ```
#[allow(dead_code)]
fn secret_input_is_not_serialize_doc() {}

#[cfg(test)]
mod tests {
    use super::*;

    /// A `SecretInput`'s backing bytes are wiped on `zeroize` (the drop path runs
    /// the same wipe). `zeroize::Zeroize for String` overwrites the byte buffer
    /// and clears it, so after zeroizing the exposed value is empty and carries
    /// none of the original secret bytes. We stay within the safe public API —
    /// `#![forbid(unsafe_code)]` rules out reading the freed allocation, and the
    /// observable post-condition (an empty, secret-free buffer) is the meaningful
    /// guarantee anyway.
    #[test]
    fn secret_input_zeroizes_on_drop() {
        let secret = "\u{2588}".repeat(64); // 192 bytes of U+2588
        let mut input = SecretInput::new(secret.clone());
        assert_eq!(input.expose(), secret, "value is intact before zeroize");

        input.zeroize();
        // The wipe ran: the buffer is empty and holds no secret byte.
        assert!(input.expose().is_empty(), "zeroize must clear the buffer");
        assert!(!input.expose().contains('\u{2588}'));
    }

    /// The `Debug` form is a fixed redaction marker — never the secret text.
    #[test]
    fn secret_input_debug_is_redacted() {
        let input = SecretInput::new("hunter2-correct-horse".to_string());
        let rendered = format!("{input:?}");
        assert_eq!(rendered, "SecretInput(***)");
        assert!(!rendered.contains("hunter2"));
    }

    /// `expose` yields the wrapped secret for a local crypto step.
    #[test]
    fn secret_input_exposes_its_value() {
        let input = SecretInput::new("correct horse".to_string());
        assert_eq!(input.expose(), "correct horse");
    }

    /// The redacted `Debug` impls must never print secret bytes. This is the
    /// observable half of the leakage guarantee (the compile-time half — that
    /// these types are not `Serialize`/`Type` — is enforced by the type system
    /// and exercised by the IPC catalogue, whose every command returns a public
    /// DTO).
    #[test]
    fn debug_redacts_secret_material() {
        let seed = SecretSeed::new([0xAB; 32]);
        let rendered = format!("{seed:?}");
        assert_eq!(rendered, "SecretSeed(<redacted>)");
        assert!(!rendered.contains("ab"), "seed Debug must not leak bytes");
    }

    /// A seed-backup string (`L309-SEED-1…`, case-insensitive prefix, hyphens and
    /// all) is masked to the placeholder while its surrounding prose survives.
    #[test]
    fn redact_log_masks_a_seed_backup_string() {
        let seed = "L309-SEED-1QPZRY9X8GF2TVDW0S3JN54KHCE6MUA7LABCD";
        let line = format!("import failed for {seed} at step 2");
        let scrubbed = redact_log(&line);
        assert!(
            !scrubbed.contains("L309-SEED") && !scrubbed.to_ascii_lowercase().contains("l309-seed"),
            "the seed prefix must be masked: {scrubbed}"
        );
        assert!(!scrubbed.contains("QPZRY9"), "the seed body must be masked");
        assert!(scrubbed.contains("import failed for"));
        assert!(scrubbed.contains("at step 2"));
        assert!(scrubbed.contains(REDACTED));
    }

    /// Both an `age1…` recipient and an `age1pqc…` recipient are masked.
    #[test]
    fn redact_log_masks_age_and_age_pqc_recipients() {
        let classical = "age1qqqsyqcyq5rqwzqfpg9scrgwpugpzysnzs23v9ccrydpk8qarc0jqqx8v9k";
        let pq = "age1pqc0lvy0kqqqsyqcyq5rqwzqfpg9scrgwpugpzysnzs23v9ccrydpk8qarc";
        let scrubbed = redact_log(&format!("wrapped to {classical} and {pq}"));
        assert!(!scrubbed.contains("age1"), "no age recipient survives");
        assert!(!scrubbed.contains("qqqsyq"), "no recipient body survives");
        assert!(scrubbed.contains("wrapped to"));
    }

    /// A long hex/base64 run (a wrapped key or a transaction-hash-length hex) is
    /// masked. A masked tx hash is the accepted over-redaction.
    #[test]
    fn redact_log_masks_long_hex_and_base64_runs() {
        let tx_hash = "4a1f9c8e7d6b5a4f3e2d1c0b9a8f7e6d5c4b3a2f1e0d9c8b7a6f5e4d3c2b1a0f9";
        let scrubbed = redact_log(&format!("submitted tx {tx_hash} ok"));
        assert!(
            !scrubbed.contains(tx_hash),
            "a tx-hash-length hex is masked"
        );
        assert!(scrubbed.contains("submitted tx"));
        assert!(scrubbed.contains("ok"));

        let b64 = "SGVsbG8gd29ybGQgdGhpcyBpcyBhIGxvbmcgYmFzZTY0IGJsb2IgcGF5bG9hZA==";
        let scrubbed_b64 = redact_log(b64);
        assert_eq!(scrubbed_b64, REDACTED, "a long base64 blob is masked whole");
    }

    /// Ordinary prose — short words separated by spaces and punctuation — is
    /// returned byte-for-byte untouched.
    #[test]
    fn redact_log_leaves_ordinary_text_untouched() {
        let ordinary = "record mirror: skipping tx because the decoded metadata is too large";
        assert_eq!(redact_log(ordinary), ordinary);
    }
}
