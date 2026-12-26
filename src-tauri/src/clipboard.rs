//! A secret on the clipboard of the system.
//!
//! What is copied is also in the history of the clipboard and on the other devices of the user.
//! A seed is to be in neither, which only the core can say: a page has no way to. It says so to
//! the system, and to the managers of clipboards, of which each has to heed it by itself. The
//! seed stays on the clipboard like anything else, until the user copies something else.

/// The system did not take it, for example because another app has the clipboard open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unavailable;

/// Put a secret on the clipboard, marked as one.
///
/// # Errors
///
/// If it cannot be put there, or not without somebody keeping it.
pub fn copy_secret(secret: &str) -> Result<(), Unavailable> {
    system::copy_secret(secret)
}

#[cfg(target_os = "macos")]
mod system {
    use objc2_app_kit::{NSPasteboard, NSPasteboardContentsOptions};
    use objc2_foundation::NSString;

    use super::Unavailable;

    /// The type that the managers of clipboards have agreed on for what they are not to keep
    /// or show (nspasteboard.org).
    const CONCEALED: &str = "org.nspasteboard.ConcealedType";
    const TEXT: &str = "public.utf8-plain-text";

    pub(super) fn copy_secret(secret: &str) -> Result<(), Unavailable> {
        put_on(&NSPasteboard::generalPasteboard(), secret)
    }

    fn put_on(board: &NSPasteboard, secret: &str) -> Result<(), Unavailable> {
        // Not for the other devices of the user.
        let ours =
            board.prepareForNewContentsWithOptions(NSPasteboardContentsOptions::CurrentHostOnly);
        let put = |text: &str, of: &str| {
            board.setString_forType(&NSString::from_str(text), &NSString::from_str(of))
        };
        if put("", CONCEALED) && put(secret, TEXT) {
            return Ok(());
        }
        clear(board, ours);
        Err(Unavailable)
    }

    /// Clear the clipboard if nobody has put anything on it since that change of it was `ours`.
    fn clear(board: &NSPasteboard, ours: isize) {
        if board.changeCount() == ours {
            board.clearContents();
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn a_secret_is_marked_as_one() {
            // One that only this test has. That of the user is left alone.
            let board = NSPasteboard::pasteboardWithUniqueName();
            let on_it = |of: &str| {
                let text = board.stringForType(&NSString::from_str(of));
                text.map(|text| text.to_string())
            };
            put_on(&board, "a seed").unwrap();
            assert_eq!(on_it(TEXT).as_deref(), Some("a seed"));
            assert!(on_it(CONCEALED).is_some());

            // What was copied after it is not ours to clear.
            let ours = board.changeCount();
            put_on(&board, "of somebody else").unwrap();
            clear(&board, ours);
            assert_eq!(on_it(TEXT).as_deref(), Some("of somebody else"));
            clear(&board, board.changeCount());
            assert_eq!(on_it(TEXT), None);
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod system {
    use std::sync::{Mutex, PoisonError};

    use zeroize::Zeroizing;

    use super::Unavailable;

    /// On Linux what was copied is had from the app that has copied it, so the connection
    /// stays as long as the app does.
    static OPEN: Mutex<Option<arboard::Clipboard>> = Mutex::new(None);

    pub(super) fn copy_secret(secret: &str) -> Result<(), Unavailable> {
        let mut open = OPEN.lock().unwrap_or_else(PoisonError::into_inner);
        let mut clipboard = match open.take() {
            Some(clipboard) => clipboard,
            None => arboard::Clipboard::new().map_err(|_| Unavailable)?,
        };
        if secretly(clipboard.set()).text(secret).is_err() {
            // It may be there all the same, for somebody to keep. What else is there is not ours
            // to clear. A connection on which that failed is not used again.
            let there = clipboard.get_text().map(Zeroizing::new);
            if there.is_ok_and(|text| *text == secret) {
                let _ = clipboard.clear();
            }
            return Err(Unavailable);
        }
        *open = Some(clipboard);
        Ok(())
    }

    #[cfg(windows)]
    fn secretly(set: arboard::Set<'_>) -> arboard::Set<'_> {
        use arboard::SetExtWindows as _;
        set.exclude_from_history()
            .exclude_from_cloud()
            .exclude_from_monitoring()
    }

    #[cfg(not(windows))]
    fn secretly(set: arboard::Set<'_>) -> arboard::Set<'_> {
        use arboard::SetExtLinux as _;
        set.exclude_from_history()
    }
}
