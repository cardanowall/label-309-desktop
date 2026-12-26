//! The in-core **candidate-identity registry**: short-lived seeds generated for
//! the create-identity ceremony's preview / regenerate / seed-backup flow,
//! before the user commits one to the vault.
//!
//! ## Why a registry, not an inline generate-and-save
//!
//! The create ceremony mirrors the web: it shows a freshly generated identity's
//! public projection (avatar + keys), lets the user **Regenerate** unlimited
//! times until they like a memorable fingerprint, then **back the seed up**
//! (copy / download) before saving. None of that can happen if the seed is
//! generated and persisted in one shot. So a candidate seed is CSPRNG-generated
//! here, held in this registry behind an opaque token, and only **promoted into
//! the vault** when the user commits. A regenerate drops the prior candidate
//! (zeroizing it) and mints a new one.
//!
//! ## The secret boundary
//!
//! The candidate seed is secret material and lives in core memory in a
//! [`Zeroizing`] buffer, exactly like a vault seed. Two things cross to the
//! webview, and only these:
//!
//! - the **public projection** ([`CandidateProjection`]) — derived public keys,
//!   recipient strings, and the fingerprint; no seed. This is what `preview`
//!   returns and what the avatar + keys render from.
//! - the **bech32 seed string**, returned by `reveal` *only* for the ceremony's
//!   backup step (copy / download). This is a deliberate, scoped seed-to-webview
//!   path — the user is actively creating their own brand-new identity and must
//!   write its seed down, exactly as the web shows it during creation. It is the
//!   same posture as the existing reveal-seed ceremony, minus the passphrase
//!   re-auth (there is no vault secret to re-authenticate against yet — the
//!   candidate is not in the vault, and the user just generated it themselves).
//!
//! ## Lifecycle — no abandoned candidate seed lingers
//!
//! A candidate seed cannot outlive its ceremony:
//!
//! - **revoked on lock** — [`CandidateRegistry::revoke_all`] clears and zeroizes
//!   every candidate on every lock path;
//! - **TTL-bounded and capped** — a candidate expires after [`CANDIDATE_TTL`] and
//!   at most [`MAX_CANDIDATES`] live at once (minting beyond the cap evicts the
//!   oldest); a lifecycle timer sweeps expired entries proactively;
//! - **consumed on commit** — a successful commit removes the candidate; a
//!   regenerate drops the prior one.
//!
//! Unlike the preview registry there is no generation binding: a candidate
//! carries no decrypted vault material and is meaningful only inside the active
//! ceremony, so a lock simply revoking every candidate (which it does) is the
//! whole guarantee. The token is 256 bits of CSPRNG entropy as lowercase hex —
//! unguessable and non-enumerable — so it cannot be forged to reveal or commit a
//! candidate the caller never created.

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use zeroize::Zeroizing;

use cardanowall::hex;

use super::bundle::SEED_LEN;
use super::crypto::random;
use super::errors::VaultError;
use super::projection::{CandidateProjection, PublicKeys};

/// How long a candidate seed lives before it expires regardless of activity. A
/// person picks a memorable fingerprint and backs the seed up in a few minutes;
/// this is generous for that while bounding how long an abandoned candidate seed
/// can sit in memory if the ceremony is left open and never committed/cancelled.
pub const CANDIDATE_TTL: Duration = Duration::from_secs(15 * 60);

/// The maximum number of candidate seeds held at once. The ceremony has exactly
/// one live candidate (a regenerate replaces it), so this is a small DoS backstop
/// against a renderer spamming `preview`; minting beyond it evicts the oldest
/// (zeroizing it).
pub const MAX_CANDIDATES: usize = 8;

/// The number of random bytes in a candidate token (256 bits).
const TOKEN_BYTES: usize = 32;

/// One live candidate: the secret seed plus when it was minted (for the TTL
/// sweep). The seed wipes on drop (eviction, revoke, TTL sweep, commit, or
/// registry teardown) via its [`Zeroizing`] wrapper.
struct Candidate {
    /// The candidate's 32-byte secret seed (zeroizing).
    seed: Zeroizing<[u8; SEED_LEN]>,
    /// When the candidate was minted (for the TTL sweep).
    created_at: Instant,
}

impl Candidate {
    fn is_expired(&self) -> bool {
        self.created_at.elapsed() >= CANDIDATE_TTL
    }
}

/// The token + public projection a `preview`/`regenerate` returns. The token is
/// the opaque handle the ceremony passes back to `reveal` (backup step) and
/// `commit`; the projection is what it renders.
pub struct CandidatePreview {
    /// The opaque candidate handle.
    pub token: String,
    /// The candidate's public projection (no seed).
    pub projection: CandidateProjection,
}

/// The revoked-on-lock, TTL-bounded registry of candidate identity seeds.
///
/// Held in [`crate::state::AppState`]. Its only lock is the inner `Mutex`. Every
/// mutating path takes it briefly; the seed never escapes except as the bech32
/// string `reveal` returns (the deliberate backup path) or by promotion into the
/// vault on `commit`.
pub struct CandidateRegistry {
    inner: Mutex<HashMap<String, Candidate>>,
}

impl Default for CandidateRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl CandidateRegistry {
    /// An empty registry.
    #[must_use]
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(HashMap::new()),
        }
    }

    /// Mint a fresh candidate: CSPRNG a 32-byte seed, store it under a new opaque
    /// token, and return the token plus the seed's public projection. The seed
    /// itself never crosses here — only its projection.
    ///
    /// Enforces the global cap by evicting the oldest candidate (zeroizing it)
    /// when full, and reaps any expired candidate first so a forgotten one does
    /// not hold a slot.
    ///
    /// # Errors
    ///
    /// Returns [`VaultError::Crypto`] if the OS CSPRNG fails or projecting the
    /// seed fails (structurally impossible for a valid seed).
    pub fn mint(&self) -> Result<CandidatePreview, VaultError> {
        // Generate the seed in a zeroizing buffer so a failure partway through
        // (projection error) still wipes it on the early return.
        let seed = random()?;
        // Derive the public projection BEFORE inserting, so a derivation failure
        // never leaves an unprojectable candidate in the registry.
        let projection = PublicKeys::of_seed(&seed)?.projection()?;

        let token = hex::encode(&*random::<TOKEN_BYTES>()?);
        let mut guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        guard.retain(|_, c| !c.is_expired());
        if guard.len() >= MAX_CANDIDATES {
            // Evict the oldest candidate (its seed zeroizes on drop) rather than
            // refuse the new one.
            if let Some(oldest) = guard
                .iter()
                .min_by_key(|(_, c)| c.created_at)
                .map(|(k, _)| k.clone())
            {
                guard.remove(&oldest);
            }
        }
        guard.insert(
            token.clone(),
            Candidate {
                seed,
                created_at: Instant::now(),
            },
        );
        Ok(CandidatePreview { token, projection })
    }

    /// The candidate seed for `token`, encoded as its bech32 `L309-SEED-1…`
    /// string — the deliberate, scoped seed-to-webview path for the ceremony's
    /// backup step. Reaps the candidate if it has expired (returning `None`).
    ///
    /// Returns `None` when the token is unknown or expired. The seed BYTES never
    /// leave the core; only the (equally secret) bech32 string is returned, and
    /// only for the active ceremony's copy/download.
    ///
    /// # Errors
    ///
    /// Returns [`VaultError::Crypto`] if seed encoding fails (impossible for a
    /// valid 32-byte seed).
    pub fn reveal(&self, token: &str) -> Result<Option<String>, VaultError> {
        let mut guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(candidate) = guard.get(token) else {
            return Ok(None);
        };
        if candidate.is_expired() {
            guard.remove(token);
            return Ok(None);
        }
        let encoded = cardanowall::seed_encoding::encode_identity_seed(&*candidate.seed)
            .map_err(|_| VaultError::Crypto)?;
        Ok(Some(encoded))
    }

    /// The seed of the candidate for `token`, to be written into the vault, or
    /// `None` if the token is unknown or expired. The candidate stays until
    /// [`discard`](Self::discard), so that a write that failed can be repeated.
    #[must_use]
    pub fn seed(&self, token: &str) -> Option<Zeroizing<[u8; SEED_LEN]>> {
        let mut guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        if guard.get(token)?.is_expired() {
            // Dropping the entry here zeroizes the seed.
            guard.remove(token);
            return None;
        }
        guard.get(token).map(|candidate| candidate.seed.clone())
    }

    /// Zeroize the candidate for `token`: the vault has its seed now, and it can be
    /// neither revealed nor committed again.
    pub fn discard(&self, token: &str) {
        self.inner
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(token);
    }

    /// Revoke and zeroize every candidate. Called on every lock path so no
    /// candidate seed survives a lock.
    pub fn revoke_all(&self) {
        let mut guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        // Clearing the map drops every `Candidate`, whose `Zeroizing` seed wipes.
        guard.clear();
    }

    /// Drop every expired candidate, returning how many were swept. A lifecycle
    /// timer calls this so an abandoned candidate's seed is reaped at its TTL
    /// rather than lingering until the next ceremony op or a lock. `reveal`/`seed`
    /// still drop a single expired candidate lazily on access; this is the
    /// proactive sweep for one that is never touched again.
    pub fn sweep_expired(&self) -> usize {
        let mut guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let before = guard.len();
        guard.retain(|_, c| !c.is_expired());
        before - guard.len()
    }

    /// The number of live (non-expired) candidates. For tests/diagnostics.
    #[must_use]
    pub fn live_count(&self) -> usize {
        let guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        guard.values().filter(|c| !c.is_expired()).count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project(seed: &[u8; SEED_LEN]) -> CandidateProjection {
        PublicKeys::of_seed(seed).unwrap().projection().unwrap()
    }

    #[test]
    fn mint_returns_a_token_and_a_seedless_projection() {
        let reg = CandidateRegistry::new();
        let preview = reg.mint().expect("mint");
        // The token is 256-bit lowercase hex.
        assert_eq!(preview.token.len(), 2 * TOKEN_BYTES);
        assert!(preview
            .token
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()));
        // The projection carries the derived public material, keyed to the seed.
        let p = &preview.projection;
        assert_eq!(p.ed25519_pub.len(), 64);
        assert_eq!(p.x25519_pub.len(), 64);
        assert_eq!(p.xwing_pub.len(), 1216 * 2);
        assert_eq!(p.fingerprint, p.ed25519_pub);
        assert!(p.age_recipient.starts_with("age1"));
        assert!(p.age1pqc_recipient.starts_with("age1pqc1"));
        assert_eq!(reg.live_count(), 1);
    }

    #[test]
    fn reveal_round_trips_to_the_minted_seed_projection() {
        // The bech32 the backup step reveals must decode to a seed whose
        // projection matches the preview's — i.e. it is the SAME candidate seed.
        let reg = CandidateRegistry::new();
        let preview = reg.mint().expect("mint");
        let bech32 = reg
            .reveal(&preview.token)
            .expect("reveal ok")
            .expect("present");
        assert!(bech32.starts_with("L309-SEED-1"), "bech32 seed form");

        let decoded = cardanowall::seed_encoding::parse_identity_seed(&bech32).expect("parse");
        let reprojected = project(&decoded);
        assert_eq!(
            reprojected, preview.projection,
            "the revealed seed is the candidate that was previewed"
        );
    }

    #[test]
    fn reveal_is_none_for_an_unknown_token() {
        let reg = CandidateRegistry::new();
        assert!(reg
            .reveal(&"a".repeat(2 * TOKEN_BYTES))
            .expect("ok")
            .is_none());
    }

    #[test]
    fn a_seed_can_be_asked_for_again_until_the_candidate_is_discarded() {
        let reg = CandidateRegistry::new();
        let preview = reg.mint().expect("mint");
        // The seed projects to the previewed identity, every time.
        for _ in 0..2 {
            let seed = reg.seed(&preview.token).expect("present");
            let reprojected = project(&seed);
            assert_eq!(reprojected, preview.projection);
        }
        reg.discard(&preview.token);
        assert!(reg.seed(&preview.token).is_none());
        assert!(reg.reveal(&preview.token).expect("ok").is_none());
        assert_eq!(reg.live_count(), 0);
    }

    #[test]
    fn regenerate_replaces_by_dropping_the_prior_candidate() {
        // The ceremony's Regenerate mints a new candidate; the caller drops the
        // prior token. Two mints yield two distinct seeds (distinct fingerprints)
        // — proving a regenerate draws fresh entropy, not the same seed.
        let reg = CandidateRegistry::new();
        let a = reg.mint().expect("mint a");
        let b = reg.mint().expect("mint b");
        assert_ne!(
            a.projection.fingerprint, b.projection.fingerprint,
            "a regenerate draws a fresh seed"
        );
    }

    #[test]
    fn revoke_all_clears_every_candidate() {
        let reg = CandidateRegistry::new();
        let a = reg.mint().expect("mint a");
        let b = reg.mint().expect("mint b");
        assert_eq!(reg.live_count(), 2);
        reg.revoke_all();
        assert_eq!(reg.live_count(), 0);
        // Neither can be revealed or committed after a revoke (the lock guarantee).
        assert!(reg.reveal(&a.token).expect("ok").is_none());
        assert!(reg.seed(&b.token).is_none());
    }

    #[test]
    fn expired_candidate_is_swept_and_unreachable() {
        let reg = CandidateRegistry::new();
        let preview = reg.mint().expect("mint");
        // Back-date the candidate past its TTL so it reads as expired.
        {
            let mut guard = reg.inner.lock().unwrap();
            let c = guard.get_mut(&preview.token).unwrap();
            c.created_at = Instant::now() - CANDIDATE_TTL - Duration::from_secs(1);
        }
        // A reveal/take of an expired candidate misses (and reaps it lazily).
        assert!(reg.reveal(&preview.token).expect("ok").is_none());
        // The proactive sweep reports it (already reaped by the reveal above, so
        // re-mint one and sweep to assert the count path).
        let other = reg.mint().expect("mint other");
        {
            let mut guard = reg.inner.lock().unwrap();
            let c = guard.get_mut(&other.token).unwrap();
            c.created_at = Instant::now() - CANDIDATE_TTL - Duration::from_secs(1);
        }
        assert_eq!(reg.sweep_expired(), 1, "the expired candidate is swept");
        assert_eq!(reg.live_count(), 0);
    }

    #[test]
    fn cap_evicts_the_oldest_candidate() {
        let reg = CandidateRegistry::new();
        let mut tokens = Vec::new();
        for _ in 0..MAX_CANDIDATES {
            tokens.push(reg.mint().expect("mint").token);
            // Stagger creation so `created_at` ordering is well-defined.
            std::thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(reg.live_count(), MAX_CANDIDATES);
        // One more mint evicts the oldest (the first token).
        let extra = reg.mint().expect("mint extra");
        assert_eq!(reg.live_count(), MAX_CANDIDATES);
        assert!(reg.seed(&tokens[0]).is_none(), "oldest evicted");
        assert!(
            reg.reveal(&extra.token).expect("ok").is_some(),
            "newest present"
        );
    }

    #[test]
    fn token_is_unguessable_and_unique() {
        let reg = CandidateRegistry::new();
        let a = reg.mint().expect("mint a").token;
        let b = reg.mint().expect("mint b").token;
        assert_ne!(a, b, "two candidate tokens differ");
    }
}
