//! The items the window has open.
//!
//! Opening an item decrypts and verifies its content in the core and holds it
//! here. The window gets a token: with it the content is shown through the
//! `stream://` protocol, saved to a file, and closed. No command returns the
//! content itself.
//!
//! An item stays open for as long as the window shows it, however long that is:
//! a film is watched for hours, a contract is left on the screen over lunch. What
//! ends it is an event and never a clock:
//!
//! - the window closes it;
//! - the vault locks, which closes every item at once;
//! - the page the window shows is loaded anew, and with it goes everything that
//!   knew the tokens.
//!
//! A token is 256 random bits, so it cannot be guessed, and is bound to the
//! unlock generation the item was opened under: once a lock moves the generation
//! on, the token is dead even before the content behind it is freed.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use rand::rngs::SysRng;
use rand::TryRng;

use crate::open::ReadyPreview;

/// The number of random bytes in a token (256 bits).
const TOKEN_BYTES: usize = 32;
/// The hex length of a token.
const TOKEN_HEX_LEN: usize = TOKEN_BYTES * 2;

/// An open item: its verified content and how a file made of it is named.
#[derive(Debug)]
pub struct OpenedItem {
    /// The verified content.
    pub content: ReadyPreview,
    /// The file name offered when it is saved.
    pub file_name: String,
    /// Whether the content was public, never encrypted. A person saving it is not
    /// told that a decrypted file is being written.
    pub is_public: bool,
}

/// Every open item, by token.
///
/// The content behind a token is shared, so reading a window of a file on the
/// disk, or writing gigabytes of it to another file, does not hold the map: the
/// other items keep being served. A reader that began before an item was closed
/// finishes with the content it has and must ask [`is_open`](Self::is_open)
/// before it hands anything out.
#[derive(Debug)]
pub struct OpenedItems {
    items: Mutex<HashMap<String, Arc<OpenedItem>>>,
    /// The live unlock generation, shared with the state that moves it.
    generation: Arc<AtomicU64>,
}

impl OpenedItems {
    /// No open items, bound to the live unlock `generation`.
    #[must_use]
    pub fn new(generation: Arc<AtomicU64>) -> Self {
        Self {
            items: Mutex::default(),
            generation,
        }
    }

    /// Hold `item` open and return its token, or `None`, dropping the content,
    /// when a lock came between the start of the open and now.
    ///
    /// The generation is read under the map's lock. A lock moves the generation
    /// first and closes everything after, so either this item is in the map in
    /// time to be closed with the rest, or it sees the new generation here.
    #[must_use = "the content is dropped if it may no longer be held"]
    pub fn hold(&self, item: OpenedItem) -> Option<String> {
        let mut items = self.lock();
        if item.content.generation != self.generation.load(Ordering::Acquire) {
            return None;
        }
        let token = random_token();
        items.insert(token.clone(), Arc::new(item));
        Some(token)
    }

    /// The open item behind `token`, if it is still open.
    #[must_use]
    pub fn get(&self, token: &str) -> Option<Arc<OpenedItem>> {
        let mut items = self.lock();
        let item = items.get(token)?;
        if item.content.generation != self.generation.load(Ordering::Acquire) {
            items.remove(token);
            return None;
        }
        Some(Arc::clone(item))
    }

    /// Whether `token` is still open.
    #[must_use]
    pub fn is_open(&self, token: &str) -> bool {
        self.get(token).is_some()
    }

    /// Close one item. Nothing happens when it is closed already.
    pub fn close(&self, token: &str) {
        self.lock().remove(token);
    }

    /// Close every item.
    pub fn close_all(&self) {
        self.lock().clear();
    }

    /// How many items are open.
    #[cfg(test)]
    pub(crate) fn count(&self) -> usize {
        self.lock().len()
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<String, Arc<OpenedItem>>> {
        self.items.lock().expect("opened-items Mutex poisoned")
    }
}

/// Whether `token` has the form of a token, which says nothing about whether it
/// opens anything.
#[must_use]
pub fn is_token(token: &str) -> bool {
    token.len() == TOKEN_HEX_LEN && token.bytes().all(|b| b.is_ascii_hexdigit())
}

/// A fresh 256-bit token as lowercase hex from the OS CSPRNG.
fn random_token() -> String {
    let mut bytes = [0u8; TOKEN_BYTES];
    SysRng
        .try_fill_bytes(&mut bytes)
        .expect("OS CSPRNG must produce a token");
    let mut token = String::with_capacity(TOKEN_HEX_LEN);
    for byte in bytes {
        token.push(char::from_digit(u32::from(byte >> 4), 16).expect("nibble is hex"));
        token.push(char::from_digit(u32::from(byte & 0x0f), 16).expect("nibble is hex"));
    }
    token
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::open::detect::{detect_file_type, PreviewRender};
    use crate::open::PreviewSource;
    use zeroize::Zeroizing;

    /// An open item over `source`, shown as `render`.
    pub(crate) fn item(
        generation: u64,
        source: PreviewSource,
        render: PreviewRender,
    ) -> OpenedItem {
        let mut detected = detect_file_type(b"");
        detected.render = render;
        OpenedItem {
            content: ReadyPreview {
                generation,
                source,
                render,
                detected,
            },
            file_name: "item.bin".to_string(),
            is_public: false,
        }
    }

    fn text(generation: u64) -> OpenedItem {
        let source = PreviewSource::Buffered(Zeroizing::new(b"secret".to_vec()));
        item(generation, source, PreviewRender::Text)
    }

    #[test]
    fn a_token_is_256_random_bits_in_lowercase_hex() {
        let token = random_token();
        assert!(is_token(&token));
        assert_eq!(token, token.to_ascii_lowercase());
        assert_ne!(token, random_token());
    }

    #[test]
    fn many_items_stay_open_side_by_side() {
        // A record may hold any number of files, and each is opened on its own.
        let opened = OpenedItems::new(Arc::new(AtomicU64::new(1)));
        let tokens: Vec<String> = (0..12).map(|_| opened.hold(text(1)).unwrap()).collect();
        assert!(tokens.iter().all(|token| opened.is_open(token)));

        opened.close(&tokens[3]);
        assert!(!opened.is_open(&tokens[3]));
        assert_eq!(opened.count(), 11);

        opened.close_all();
        assert_eq!(opened.count(), 0);
    }

    #[test]
    fn a_lock_during_the_open_keeps_the_content_out() {
        let generation = Arc::new(AtomicU64::new(4));
        let opened = OpenedItems::new(Arc::clone(&generation));
        let item = text(4);
        generation.fetch_add(1, Ordering::Release);
        assert!(opened.hold(item).is_none());
        assert_eq!(opened.count(), 0);
    }

    #[test]
    fn a_token_is_dead_as_soon_as_the_generation_moves() {
        let generation = Arc::new(AtomicU64::new(4));
        let opened = OpenedItems::new(Arc::clone(&generation));
        let token = opened.hold(text(4)).unwrap();
        generation.fetch_add(1, Ordering::Release);
        assert!(!opened.is_open(&token));
        // The content went with it: moving back does not revive the token.
        generation.fetch_sub(1, Ordering::Release);
        assert!(!opened.is_open(&token));
    }

    #[test]
    fn content_in_use_does_not_hold_the_others() {
        // A save of a large item has its content for as long as it writes.
        let opened = OpenedItems::new(Arc::new(AtomicU64::new(1)));
        let (saved, shown) = (opened.hold(text(1)).unwrap(), opened.hold(text(1)).unwrap());
        let writing = opened.get(&saved).unwrap();
        assert!(opened.is_open(&shown));
        opened.close(&saved);
        assert_eq!(writing.content.source.len(), 6);
        assert!(!opened.is_open(&saved));
    }
}
