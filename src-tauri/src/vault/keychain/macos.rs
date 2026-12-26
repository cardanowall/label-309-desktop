//! The item in the keychain of macOS that has all the secrets of the app.
//!
//! The item is named so that a person knows whose it is: the system shows the name when it
//! asks whether the app may read it.

use security_framework::base::Error;
use security_framework::os::macos::keychain::SecKeychain;
use security_framework::os::macos::keychain_item::SecKeychainItem;
use zeroize::Zeroizing;

use super::one_item::Place;
use crate::vault::errors::VaultError;

const NAME: &str = "CardanoWall Desktop";
const ACCOUNT: &str = "secrets";

/// `errSecItemNotFound`.
const NOT_FOUND: i32 = -25300;

/// The item, in the keychain where the user has new ones put.
#[derive(Default)]
pub struct SystemItem {
    /// Once it was found. To write it by this asks nobody, while to look for it by its name
    /// reads it, which can bring up the question of the system.
    item: Option<SecKeychainItem>,
}

fn unavailable(err: &Error) -> VaultError {
    // Its text is about the system and never has the secret.
    eprintln!("the system keychain: {err}");
    VaultError::KeychainUnavailable
}

impl SystemItem {
    fn add(&mut self, bytes: &[u8]) -> Result<(), Error> {
        let keychain = SecKeychain::default()?;
        // It fails if there is one by now, which nobody here has read.
        keychain.add_generic_password(NAME, ACCOUNT, bytes)?;
        // Nobody is asked: the app that made an item may read it.
        let made = keychain.find_generic_password(NAME, ACCOUNT);
        self.item = made.ok().map(|(_, item)| item);
        Ok(())
    }
}

impl Place for SystemItem {
    fn read(&mut self) -> Result<Option<Zeroizing<Vec<u8>>>, VaultError> {
        let found = SecKeychain::default()
            .and_then(|keychain| keychain.find_generic_password(NAME, ACCOUNT));
        match found {
            Ok((bytes, item)) => {
                self.item = Some(item);
                Ok(Some(Zeroizing::new(bytes.to_vec())))
            }
            Err(err) if err.code() == NOT_FOUND => Ok(None),
            Err(err) => Err(unavailable(&err)),
        }
    }

    fn write(&mut self, bytes: &[u8]) -> Result<(), VaultError> {
        let written = match &mut self.item {
            Some(item) => match item.set_password(bytes) {
                // Somebody has deleted it since. What was in it is all here.
                Err(err) if err.code() == NOT_FOUND => self.add(bytes),
                done => done,
            },
            None => self.add(bytes),
        };
        written.map_err(|err| unavailable(&err))
    }
}
