//! The file that a seed is saved in: made here from the seed, and written where the user
//! chose in the save dialog of the system, never where the window says.
//!
//! It says in the language of the app what it is and what becomes of whoever loses it,
//! for it may be found years later by somebody who has forgotten. The seed and the keys
//! are each on a line of their own, so that they can be copied whole.
//!
//! The full path is never logged or returned; the caller gets only whether a file was
//! written, and its name.

use std::io::Write as _;

use serde::{Deserialize, Serialize};
use specta::Type;
use zeroize::Zeroizing;

use cardanowall::seed_encoding::encode_identity_seed;

use super::errors::VaultError;
use super::projection::PublicKeys;
use crate::native_i18n::SeedFileStrings;
use crate::saves::{Destination, SaveError, Saves};

/// The non-secret result of a seed export. **No seed bytes, no full path.**
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ExportResultDto {
    /// Whether a file was written (false if the user cancelled the dialog).
    pub written: bool,
    /// The chosen file's basename only — never the full path, to keep the
    /// home-dir layout out of the webview and logs.
    pub path_basename: String,
}

impl ExportResultDto {
    /// The result for a cancelled dialog.
    #[must_use]
    pub fn cancelled() -> Self {
        Self {
            written: false,
            path_basename: String::new(),
        }
    }
}

/// How wide the text of the file is, in characters.
const WIDTH: usize = 72;

/// How much of the signing key is enough to tell one identity from another.
const FINGERPRINT_LEN: usize = 16;

/// An identity as it is written into the file.
pub struct SavedIdentity<'a> {
    /// Its seed.
    pub seed: &'a [u8; 32],
    /// What it is called, or nothing.
    pub label: &'a str,
    /// When it was created (ISO 8601).
    pub created_at: &'a str,
}

/// The name of the file that is offered for the identity with this signing key: more than
/// one of them may be kept in the same place.
#[must_use]
pub fn seed_file_name(ed25519_pub: &str) -> String {
    let fingerprint = &ed25519_pub[..FINGERPRINT_LEN.min(ed25519_pub.len())];
    format!("cardanowall-identity-{fingerprint}.txt")
}

/// What is written into the file of an identity. As secret as the seed itself.
///
/// It is made while the vault is open, and written without holding on to that: a disk may
/// take as long as it likes, and a lock does not wait for one.
pub struct SeedFile(Zeroizing<String>);

impl SeedFile {
    /// The file for `identity`, which says in `words` what it is.
    ///
    /// # Errors
    ///
    /// [`VaultError::Crypto`] if the seed cannot be put into words.
    pub fn of(identity: &SavedIdentity<'_>, words: &SeedFileStrings) -> Result<Self, VaultError> {
        text_of(identity, words).map(Self)
    }

    /// Write it to `place`, readable by the user alone. After a crash there is the whole
    /// file or nothing. `allowed` says whether the session that the seed is from is still
    /// open; see [`Saves::write`].
    ///
    /// # Errors
    ///
    /// The errors of [`Saves::write`].
    pub fn save(
        &self,
        saves: &Saves,
        place: &Destination,
        allowed: &dyn Fn() -> bool,
    ) -> Result<(), SaveError> {
        saves.write(place, allowed, |file| {
            file.write_all(self.0.as_bytes())?;
            Ok(())
        })
    }
}

fn text_of(
    identity: &SavedIdentity<'_>,
    words: &SeedFileStrings,
) -> Result<Zeroizing<String>, VaultError> {
    let seed = encode_identity_seed(identity.seed)
        .map(Zeroizing::new)
        .map_err(|_| VaultError::Crypto)?;
    let keys = PublicKeys::of_seed(identity.seed)?.projection()?;
    let label = identity.label.trim();
    let day = identity.created_at.get(..10).unwrap_or_default();
    let heavy = "=".repeat(WIDTH);
    let light = "-".repeat(WIDTH);

    // Large enough for all of it, so that it does not move and leave a copy behind.
    let mut text = Zeroizing::new(String::with_capacity(16 * 1024));
    let mut line = |parts: &[&str]| {
        for part in parts {
            text.push_str(part);
        }
        text.push('\n');
    };
    line(&[&heavy]);
    line(&[&words.title]);
    line(&[&heavy]);
    line(&[&wrapped(&words.intro)]);
    line(&[]);
    if !label.is_empty() {
        line(&[&words.label, ": ", label]);
    }
    line(&[
        &words.fingerprint,
        ": ",
        &keys.fingerprint[..FINGERPRINT_LEN],
    ]);
    line(&[&words.created, ": ", day]);
    line(&[]);
    line(&[&light]);
    line(&[&words.public_header]);
    line(&[&light]);
    line(&[&wrapped(&words.public_intro)]);
    for (name, value) in [
        (&words.post_quantum_address, &keys.age1pqc_recipient),
        (&words.classical_address, &keys.age_recipient),
        (&words.signing_key, &keys.ed25519_pub),
    ] {
        line(&[]);
        line(&[name]);
        line(&[value]);
    }
    line(&[]);
    line(&[&light]);
    line(&[&words.secret_header]);
    line(&[&light]);
    line(&[&wrapped(&words.secret_warning)]);
    line(&[]);
    line(&[&words.seed]);
    line(&[&seed]);
    Ok(text)
}

/// `prose` in lines of at most [`WIDTH`] characters, broken between words. A language
/// that has no spaces between them stays on one line, as is usual in a text file.
fn wrapped(prose: &str) -> String {
    let mut out = String::new();
    let mut width = 0;
    for word in prose.split(' ').filter(|word| !word.is_empty()) {
        let needed = word.chars().count();
        if width > 0 {
            let fits = width + 1 + needed <= WIDTH;
            out.push(if fits { ' ' } else { '\n' });
            width = if fits { width + 1 } else { 0 };
        }
        out.push_str(word);
        width += needed;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native_i18n::native_strings;
    use crate::settings::AppLocale;
    use cardanowall::seed_encoding::parse_identity_seed;
    use tempfile::TempDir;

    const SEED: [u8; 32] = [0x42; 32];

    fn identity(label: &str) -> SavedIdentity<'_> {
        SavedIdentity {
            seed: &SEED,
            label,
            created_at: "2026-12-26T10:00:00Z",
        }
    }

    #[test]
    fn whoever_has_the_file_has_the_identity_and_its_keys() {
        let keys = PublicKeys::of_seed(&SEED).unwrap().projection().unwrap();
        for locale in [AppLocale::En, AppLocale::Ja, AppLocale::Ru] {
            let words = &native_strings(locale).seed_file;
            let text = text_of(&identity("Ada"), words).unwrap();
            let seeds: Vec<_> = text
                .lines()
                .filter_map(|line| parse_identity_seed(line).ok())
                .filter(|seed| *seed == SEED)
                .collect();
            assert_eq!(seeds.len(), 1, "{locale:?}");
            for key in [
                &keys.age1pqc_recipient,
                &keys.age_recipient,
                &keys.ed25519_pub,
            ] {
                assert!(text.lines().any(|line| line == key), "{locale:?}");
            }
            assert!(text.contains("Ada") && text.contains("2026-12-26"));
        }
    }

    #[test]
    fn an_identity_without_a_name_has_no_line_for_it() {
        let words = &native_strings(AppLocale::En).seed_file;
        let named = text_of(&identity("Ada"), words).unwrap().lines().count();
        let unnamed = text_of(&identity("  "), words).unwrap().lines().count();
        assert_eq!(unnamed, named - 1);
    }

    #[test]
    fn prose_is_broken_between_words_and_loses_none() {
        let prose = "a file that is kept for years ".repeat(8);
        let text = wrapped(&prose);
        assert!(text.lines().count() > 1);
        assert!(text.lines().all(|line| line.chars().count() <= WIDTH));
        assert_eq!(text.replace('\n', " "), prose.trim_end());
    }

    #[test]
    fn it_is_written_over_what_was_there_for_the_user_alone() {
        let dir = TempDir::new().unwrap();
        let saves = Saves::new(dir.path()).unwrap();
        let path = dir.path().join("identity.txt");
        std::fs::write(&path, b"an older file, readable by all").unwrap();
        let words = &native_strings(AppLocale::En).seed_file;

        let file = SeedFile::of(&identity("Ada"), words).unwrap();
        let place = Destination::chosen(path.clone());
        file.save(&saves, &place, &|| true).unwrap();
        let written = std::fs::read_to_string(&path).unwrap();
        assert_eq!(written, *text_of(&identity("Ada"), words).unwrap());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
    }

    #[test]
    fn its_name_tells_one_identity_from_another() {
        let of = |seed: [u8; 32]| {
            let keys = PublicKeys::of_seed(&seed).unwrap().projection().unwrap();
            seed_file_name(&keys.ed25519_pub)
        };
        assert_ne!(of([1; 32]), of([2; 32]));
    }
}
