//! Whose page asks.
//!
//! The window shows two kinds of pages: the app's own, and opened content, which anybody
//! may have written. An opened document is in a frame that runs no script and has no
//! origin, and it is served with a policy that says the same once more. This is the next
//! line: if a document ever got to run a script, its origin gives it away. Tauri itself
//! would let it through, because it counts every protocol the app serves as the app's.

use tauri::http::{header, HeaderMap};
use url::Url;

/// Where the app's own pages are served from.
pub const APP_ORIGIN: &str = if cfg!(windows) {
    "http://tauri.localhost"
} else {
    "tauri://localhost"
};

/// Where opened content is served from.
const CONTENT_ORIGIN: &str = if cfg!(windows) {
    "http://stream.localhost"
} else {
    "stream://localhost"
};

/// Where the app's pages are served from while the app is being developed (`devUrl`).
const DEV_ORIGIN: &str = "http://localhost:1420";

/// The origins of the app's own pages.
fn app_origins() -> impl Iterator<Item = &'static str> {
    std::iter::once(APP_ORIGIN).chain(tauri::is_dev().then_some(DEV_ORIGIN))
}

/// The origin of a request, if it is a page of the app that sent it. The browser writes
/// it, not the page.
///
/// A request without one is not known to be the app's. Tauri has a second way for
/// commands, which carries only what the page writes itself. The window does not take it
/// (see `ipc/bridge.js`), and this closes it.
#[must_use]
pub fn of_app(headers: &HeaderMap) -> Option<&'static str> {
    let origin = headers.get(header::ORIGIN)?.to_str().ok()?;
    app_origins().find(|&own| own == origin)
}

/// Whether a frame of the window may go to `url`.
///
/// Only the app's own pages and the content it serves may be there: a page from
/// elsewhere would stand in the place of the app. The system asks about every frame, not
/// only about the window itself, so the address of opened content has to be allowed for a
/// document to be shown at all. A document cannot move the window to it or anywhere
/// else, because its frame does not let it.
#[must_use]
pub fn may_show(url: &Url) -> bool {
    app_origins().chain([CONTENT_ORIGIN]).any(|own| {
        // Not by [`Url::origin`], which is the same for no two addresses with a scheme of
        // the app's own.
        Url::parse(own).is_ok_and(|own| {
            let parts = |url: &Url| (url.scheme().to_string(), url.port());
            parts(url) == parts(&own) && url.host_str() == own.host_str()
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn from(origin: &str) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(header::ORIGIN, origin.parse().unwrap());
        headers
    }

    #[test]
    fn only_a_page_of_the_app_is_the_app() {
        assert_eq!(of_app(&from(APP_ORIGIN)), Some(APP_ORIGIN));
        for other in [
            CONTENT_ORIGIN,
            "null",
            "https://label309.org",
            "tauri://localhost.example",
            "http://localhost:1421",
        ] {
            assert_eq!(of_app(&from(other)), None, "{other}");
        }
        assert_eq!(of_app(&HeaderMap::new()), None);
    }

    #[test]
    fn the_window_goes_nowhere_but_to_the_app_and_what_it_serves() {
        let token = "a".repeat(64);
        for own in [
            format!("{APP_ORIGIN}/index.html"),
            format!("{CONTENT_ORIGIN}/{token}"),
        ] {
            assert!(may_show(&Url::parse(&own).unwrap()), "{own}");
        }
        for other in [
            "https://label309.org",
            "http://example.com",
            "http://localhost:1421/",
            "http://127.0.0.1/",
            "stream://evil.example/x",
            "https://stream.localhost.evil.example/x",
            "https://tauri.localhost/x",
            "tauri://evil.example/x",
            "ipc://localhost/x",
            "ftp://tauri.localhost/x",
            "file:///etc/hosts",
            "about:blank",
            "data:text/html,x",
        ] {
            assert!(!may_show(&Url::parse(other).unwrap()), "{other}");
        }
    }
}
