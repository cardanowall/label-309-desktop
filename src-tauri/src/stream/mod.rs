//! The `stream://` custom protocol: how verified plaintext reaches the webview.
//!
//! No command ever returns plaintext bytes. An open item is held in the core (see
//! [`crate::open::opened`]) and the webview gets a token. It points an `<img>` /
//! sandboxed iframe / PDF.js / media element at `stream://localhost/<token>`, and
//! [`serve_request`] answers with the bytes: honouring HTTP range requests for
//! media seeking, deriving the Content-Type from the core's own magic-byte
//! detection (never a renderer-declared type), and carrying a strict response CSP
//! for document types.
//!
//! One token answers many requests, since a media element or PDF.js reads a file
//! in ranges, and it answers them for as long as the item is open. Every response
//! is `Cache-Control: no-store` without `ETag` or `Last-Modified`, so nothing of
//! it is left in a cache for later.

mod page;

use tauri::http::{header, Request, Response, StatusCode};

use crate::open::detect::PreviewRender;
use crate::open::opened::{is_token, OpenedItems};
use crate::origin;

/// Whether a [`PreviewRender`] is a document type (html/svg/text-family) that
/// must be served to a sandboxed iframe with the strict response CSP. PDF is
/// fetched by PDF.js (not framed as a document), and media/raster are not
/// documents.
#[must_use]
pub fn is_document_render(render: PreviewRender) -> bool {
    matches!(
        render,
        PreviewRender::Html
            | PreviewRender::Svg
            | PreviewRender::Text
            | PreviewRender::Json
            | PreviewRender::Csv
    )
}

/// The Content-Type to serve for a render kind, derived from the core's detection
/// and never free-form. Text-family always serves `text/plain; charset=utf-8` so
/// an attacker-controlled text blob cannot coax the iframe into HTML parsing;
/// HTML/SVG serve their own type (rendered inert by the sandbox + response CSP).
///
/// `detected_mime` supplies the concrete image/media MIME for `Raster`/`Audio`/
/// `Video` (the only kinds whose precise type the magic-byte pass resolves);
/// every other kind has a fixed type. Returns `None` for what is not shown:
/// an item the window cannot show is open only to be saved, and is never served.
#[must_use]
pub fn content_type_for(render: PreviewRender, detected_mime: Option<&str>) -> Option<String> {
    let ct = match render {
        PreviewRender::Text | PreviewRender::Json | PreviewRender::Csv => {
            "text/plain; charset=utf-8".to_string()
        }
        PreviewRender::Html => "text/html; charset=utf-8".to_string(),
        PreviewRender::Svg => "image/svg+xml".to_string(),
        PreviewRender::Pdf => "application/pdf".to_string(),
        PreviewRender::Raster | PreviewRender::Audio | PreviewRender::Video => {
            detected_mime?.to_string()
        }
        PreviewRender::TooLarge | PreviewRender::None => return None,
    };
    Some(ct)
}

/// The strict, defense-in-depth response CSP for document responses (html / svg /
/// text-family served to a sandboxed iframe).
///
/// The iframe `sandbox` (no `allow-scripts`, no `allow-same-origin`) already makes
/// scripts inert and the document an opaque origin; this header is the second
/// layer: no script, no network of any kind, no `stream:` sub-resource (so an
/// untrusted document cannot reference another handle), only inline styles and
/// `data:` images. `sandbox` in the CSP re-asserts the sandbox even if the
/// embedding attribute is somehow stripped.
pub const DOCUMENT_RESPONSE_CSP: &str = "default-src 'none'; img-src data:; \
     style-src 'unsafe-inline'; font-src data:; base-uri 'none'; form-action 'none'; \
     frame-src 'none'; object-src 'none'; sandbox";

/// A parsed HTTP Range request outcome over a buffer of `total` bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RangeOutcome {
    /// No `Range` header (or a multi-range / unparsable one we serve as full):
    /// respond `200` with the whole buffer.
    Full,
    /// A single satisfiable range `[start, end]` (inclusive): respond `206`.
    Partial { start: u64, end: u64 },
    /// A syntactically valid but unsatisfiable range (e.g. start past EOF):
    /// respond `416` with `Content-Range: bytes */total`.
    Unsatisfiable,
}

/// Parse an HTTP `Range` header value over a `total`-byte buffer per RFC 7233.
///
/// Supports the single-range forms `bytes=a-b`, `bytes=a-` and `bytes=-n`. A
/// multi-range value (a comma) is intentionally served as `Full` (`200`) rather
/// than multipart. A malformed value is also `Full`. An empty buffer makes any
/// concrete range `Unsatisfiable`.
///
/// `header` is the raw header value (the part after `Range:`), e.g. `bytes=0-99`.
#[must_use]
pub fn parse_range(header: &str, total: u64) -> RangeOutcome {
    let spec = match header.trim().strip_prefix("bytes=") {
        Some(s) => s.trim(),
        None => return RangeOutcome::Full,
    };
    // Multi-range: ignore the Range entirely and serve the full body (no
    // multipart/byteranges support).
    if spec.contains(',') {
        return RangeOutcome::Full;
    }
    let Some((raw_start, raw_end)) = spec.split_once('-') else {
        return RangeOutcome::Full;
    };
    let raw_start = raw_start.trim();
    let raw_end = raw_end.trim();

    if raw_start.is_empty() {
        // Suffix form `bytes=-n`: the last `n` bytes.
        let Ok(suffix) = raw_end.parse::<u64>() else {
            return RangeOutcome::Full;
        };
        if total == 0 || suffix == 0 {
            return RangeOutcome::Unsatisfiable;
        }
        let len = suffix.min(total);
        let start = total - len;
        return RangeOutcome::Partial {
            start,
            end: total - 1,
        };
    }

    let Ok(start) = raw_start.parse::<u64>() else {
        return RangeOutcome::Full;
    };
    if start >= total {
        // Start at or past EOF (covers the empty-buffer case): unsatisfiable.
        return RangeOutcome::Unsatisfiable;
    }
    let end = if raw_end.is_empty() {
        total - 1
    } else {
        match raw_end.parse::<u64>() {
            // Clamp an over-long end to the last byte (RFC 7233 §2.1).
            Ok(e) => e.min(total - 1),
            Err(_) => return RangeOutcome::Full,
        }
    };
    if end < start {
        return RangeOutcome::Unsatisfiable;
    }
    RangeOutcome::Partial { start, end }
}

/// Answer a `stream://` request from the open items.
///
/// The single place every response posture is applied: `Cache-Control: no-store`
/// and no `ETag`/`Last-Modified` (never cacheable/bookmarkable),
/// `X-Content-Type-Options: nosniff` and the core-derived Content-Type (never a
/// renderer-declared type), `Accept-Ranges: bytes` + RFC 7233 single-range
/// handling (`206`/`200`/`416`), the strict document response CSP + `sandbox`
/// for html/svg/text-family, and an exact-origin CORS header (never `*`) so
/// PDF.js `fetch()` passes the cross-scheme CORS check.
///
/// A token that opens nothing, or an item the window cannot show, yields `404`
/// with an empty body; the token is never echoed and plaintext never logged.
///
/// This reads the disk for a large item, so it belongs on a thread that may
/// block. The read holds no lock that another item waits for.
#[must_use]
pub fn serve_request(opened: &OpenedItems, request: &Request<Vec<u8>>) -> Response<Vec<u8>> {
    let Some(token) = token_from_uri(&request.uri().to_string()) else {
        return not_found();
    };
    let Some(item) = opened.get(&token) else {
        return not_found();
    };
    let content = &item.content;
    let Some(content_type) = content_type_for(content.render, content.detected.mime.as_deref())
    else {
        return not_found();
    };

    let total = content.source.len();
    let is_page = content.render == PreviewRender::Html;
    // A page is served otherwise than it is stored, so a range of it would mean nothing.
    let range = request
        .headers()
        .get(header::RANGE)
        .filter(|_| !is_page)
        .and_then(|v| v.to_str().ok())
        .map_or(RangeOutcome::Full, |h| parse_range(h, total));
    // A read that fails is a 404 and never wrong bytes.
    let (body, served) = match range {
        RangeOutcome::Unsatisfiable => return unsatisfiable(total),
        RangeOutcome::Full => (content.source.whole(), None),
        RangeOutcome::Partial { start, end } => (content.source.window(start, end), Some(start)),
    };
    let Some(mut body) = body else {
        return not_found();
    };
    if is_page {
        body = page::shown(&body);
    }
    // The item may have been closed, or the vault locked, while this was reading.
    if !opened.is_open(&token) {
        return not_found();
    }

    let mut builder = Response::builder()
        .header(header::CACHE_CONTROL, "no-store")
        .header(header::ACCEPT_RANGES, "bytes")
        .header("X-Content-Type-Options", "nosniff")
        .header(header::CONTENT_TYPE, content_type)
        .header(header::CONTENT_LENGTH, body.len().to_string())
        .header("Access-Control-Allow-Headers", "Range");

    // PDF.js fetches a document from a page of the app, whose origin differs from system
    // to system and is named exactly. Any other page gets no permission to read it.
    // `Vary` keeps an answer for one from being given to another.
    if let Some(origin) = origin::of_app(request.headers()) {
        builder = builder
            .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, origin)
            .header(header::VARY, header::ORIGIN.as_str());
    }

    // Document types (html/svg/text-family) carry the strict response CSP so an
    // untrusted document is inert even beyond the sandbox attribute.
    if is_document_render(content.render) {
        builder = builder
            .header(header::CONTENT_SECURITY_POLICY, DOCUMENT_RESPONSE_CSP)
            // The policy does not govern the look-up of the servers a document names.
            .header("X-DNS-Prefetch-Control", "off");
    }

    let (status, builder) = match served {
        // The end comes from the body and not from the request: one response
        // carries at most a bounded window, and the client asks for the rest.
        Some(start) => (
            StatusCode::PARTIAL_CONTENT,
            builder.header(
                header::CONTENT_RANGE,
                format!("bytes {start}-{}/{total}", start + body.len() as u64 - 1),
            ),
        ),
        None => (StatusCode::OK, builder),
    };

    // The one copy that leaves the core: it is moved out of its `Zeroizing`
    // wrapper into the response, on its way to the screen.
    builder
        .status(status)
        .body(std::mem::take(&mut *body))
        .unwrap_or_else(|_| not_found())
}

/// A `404 Not Found` with an empty body and `no-store` (no token echo, no detail).
#[must_use]
pub fn not_found() -> Response<Vec<u8>> {
    Response::builder()
        .status(StatusCode::NOT_FOUND)
        .header(header::CACHE_CONTROL, "no-store")
        .body(Vec::new())
        .expect("static 404 builds")
}

/// A `416 Range Not Satisfiable` with `Content-Range: bytes */len`.
fn unsatisfiable(total: u64) -> Response<Vec<u8>> {
    Response::builder()
        .status(StatusCode::RANGE_NOT_SATISFIABLE)
        .header(header::CACHE_CONTROL, "no-store")
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CONTENT_RANGE, format!("bytes */{total}"))
        .body(Vec::new())
        .expect("static 416 builds")
}

/// Extract the token from a `stream://` request URL path.
///
/// Both platform forms land here: the macOS/Linux custom protocol
/// `stream://localhost/<token>` and the Windows
/// `http://stream.localhost/<token>` form. We take the last non-empty path
/// segment as the token, so a host of `localhost` (or `stream.localhost`) and any
/// leading slashes are tolerated. Returns `None` for a tokenless URL.
#[must_use]
pub fn token_from_uri(uri: &str) -> Option<String> {
    // Strip a fragment/query if present, then take the final path segment.
    let path = uri.split(['?', '#']).next().unwrap_or(uri);
    let token = path.rsplit('/').find(|s| !s.is_empty())?;
    // Reject anything that is not a token, so a crafted path cannot smuggle a
    // host or a scheme into the lookup key.
    is_token(token).then(|| token.to_ascii_lowercase())
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::Arc;

    use super::*;
    use crate::open::opened::tests::item;
    use crate::open::spill::{SpillWriter, MAX_RESPONSE_WINDOW_BYTES, SPILL_CHUNK_BYTES};
    use crate::open::PreviewSource;
    use crate::origin::APP_ORIGIN;
    use zeroize::Zeroizing;

    fn opened() -> OpenedItems {
        OpenedItems::new(Arc::new(AtomicU64::new(1)))
    }

    /// Open `bytes` held in memory, to be shown as `render` with `mime`.
    fn open(
        opened: &OpenedItems,
        bytes: &[u8],
        render: PreviewRender,
        mime: Option<&str>,
    ) -> String {
        let source = PreviewSource::Buffered(Zeroizing::new(bytes.to_vec()));
        let mut item = item(1, source, render);
        item.content.detected.mime = mime.map(str::to_string);
        opened.hold(item).expect("held at the live generation")
    }

    /// Open `bytes` held in a file on the disk, as a video.
    fn open_spilled(opened: &OpenedItems, bytes: &[u8]) -> String {
        let mut spill =
            SpillWriter::create_in(crate::disk::Room::in_folder(&std::env::temp_dir())).unwrap();
        std::io::Write::write_all(&mut spill, bytes).unwrap();
        let source = PreviewSource::OnDisk(spill.finish().unwrap());
        let mut item = item(1, source, PreviewRender::Video);
        item.content.detected.mime = Some("video/mp4".to_string());
        opened.hold(item).expect("held at the live generation")
    }

    fn pattern(len: usize) -> Vec<u8> {
        (0..len).map(|i| (i % 251) as u8).collect()
    }

    #[test]
    fn a_file_on_the_disk_is_served_whole_and_in_ranges() {
        let opened = opened();
        // Longer than one bounded read, so a whole body takes several.
        let content = pattern(MAX_RESPONSE_WINDOW_BYTES + 4096);
        let token = open_spilled(&opened, &content);

        let whole = serve_request(&opened, &req(&token, None));
        assert_eq!(whole.status(), StatusCode::OK);
        assert!(whole.body() == &content);

        let (start, end) = (SPILL_CHUNK_BYTES - 5, SPILL_CHUNK_BYTES + 5);
        let part = serve_request(&opened, &req(&token, Some(&format!("bytes={start}-{end}"))));
        assert_eq!(part.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(part.body(), &content[start..=end]);
    }

    #[test]
    fn a_range_wider_than_one_read_says_what_it_carries() {
        // `Content-Range` and `Content-Length` must agree, or the player loses the
        // rest of the file.
        let opened = opened();
        let len = MAX_RESPONSE_WINDOW_BYTES + 4096;
        let token = open_spilled(&opened, &pattern(len));
        let resp = serve_request(&opened, &req(&token, Some("bytes=0-")));
        assert_eq!(resp.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(resp.body().len(), MAX_RESPONSE_WINDOW_BYTES);
        assert_eq!(
            resp.headers()[header::CONTENT_RANGE].to_str().unwrap(),
            format!("bytes 0-{}/{len}", MAX_RESPONSE_WINDOW_BYTES - 1)
        );
        assert_eq!(
            resp.headers()[header::CONTENT_LENGTH].to_str().unwrap(),
            MAX_RESPONSE_WINDOW_BYTES.to_string()
        );
    }

    #[test]
    fn a_closed_item_and_a_locked_vault_serve_nothing() {
        let generation = Arc::new(AtomicU64::new(1));
        let opened = OpenedItems::new(Arc::clone(&generation));
        let (closed, kept) = (open_spilled(&opened, b"one"), open_spilled(&opened, b"two"));
        opened.close(&closed);
        let resp = serve_request(&opened, &req(&closed, None));
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
        assert!(resp.body().is_empty());
        assert_eq!(serve_request(&opened, &req(&kept, None)).body(), b"two");

        generation.fetch_add(1, Ordering::Release);
        let locked = serve_request(&opened, &req(&kept, None));
        assert_eq!(locked.status(), StatusCode::NOT_FOUND);
        assert!(locked.body().is_empty());
    }

    #[test]
    fn an_item_the_window_cannot_show_is_not_served() {
        // It is open so that it can be saved.
        let opened = opened();
        let token = open(&opened, b"MZ", PreviewRender::None, None);
        assert!(opened.is_open(&token));
        let resp = serve_request(&opened, &req(&token, None));
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
        assert!(resp.body().is_empty());
    }

    #[test]
    fn token_from_uri_parses_both_platform_forms() {
        let tok = "a".repeat(64);
        assert_eq!(
            token_from_uri(&format!("stream://localhost/{tok}")).as_deref(),
            Some(tok.as_str())
        );
        assert_eq!(
            token_from_uri(&format!("http://stream.localhost/{tok}")).as_deref(),
            Some(tok.as_str())
        );
        // Query/fragment are stripped.
        assert_eq!(
            token_from_uri(&format!("stream://localhost/{tok}?x=1")).as_deref(),
            Some(tok.as_str())
        );
    }

    #[test]
    fn token_from_uri_rejects_non_hex_and_wrong_length() {
        assert!(token_from_uri("stream://localhost/not-a-token").is_none());
        assert!(token_from_uri("stream://localhost/").is_none());
        assert!(token_from_uri(&format!("stream://localhost/{}", "a".repeat(63))).is_none());
        assert!(token_from_uri(&format!("stream://localhost/{}", "g".repeat(64))).is_none());
    }

    #[test]
    fn parse_range_full_when_absent_or_multi() {
        assert_eq!(parse_range("", 100), RangeOutcome::Full);
        assert_eq!(parse_range("bytes=0-9,20-29", 100), RangeOutcome::Full);
        assert_eq!(parse_range("nonsense", 100), RangeOutcome::Full);
    }

    #[test]
    fn parse_range_closed_interval() {
        assert_eq!(
            parse_range("bytes=0-99", 1000),
            RangeOutcome::Partial { start: 0, end: 99 }
        );
        assert_eq!(
            parse_range("bytes=10-19", 1000),
            RangeOutcome::Partial { start: 10, end: 19 }
        );
    }

    #[test]
    fn parse_range_open_ended_and_suffix() {
        assert_eq!(
            parse_range("bytes=500-", 1000),
            RangeOutcome::Partial {
                start: 500,
                end: 999
            }
        );
        assert_eq!(
            parse_range("bytes=-100", 1000),
            RangeOutcome::Partial {
                start: 900,
                end: 999
            }
        );
        // Suffix larger than the buffer clamps to the whole buffer.
        assert_eq!(
            parse_range("bytes=-5000", 1000),
            RangeOutcome::Partial { start: 0, end: 999 }
        );
    }

    #[test]
    fn parse_range_clamps_overlong_end() {
        assert_eq!(
            parse_range("bytes=990-100000", 1000),
            RangeOutcome::Partial {
                start: 990,
                end: 999
            }
        );
    }

    #[test]
    fn parse_range_unsatisfiable_past_eof() {
        assert_eq!(
            parse_range("bytes=1000-1001", 1000),
            RangeOutcome::Unsatisfiable
        );
        assert_eq!(
            parse_range("bytes=1000-", 1000),
            RangeOutcome::Unsatisfiable
        );
        // Any concrete range on an empty buffer is unsatisfiable.
        assert_eq!(parse_range("bytes=0-0", 0), RangeOutcome::Unsatisfiable);
        assert_eq!(parse_range("bytes=-1", 0), RangeOutcome::Unsatisfiable);
    }

    #[test]
    fn content_type_text_family_is_plain() {
        assert_eq!(
            content_type_for(PreviewRender::Text, None).as_deref(),
            Some("text/plain; charset=utf-8")
        );
        assert_eq!(
            content_type_for(PreviewRender::Json, None).as_deref(),
            Some("text/plain; charset=utf-8")
        );
        assert_eq!(
            content_type_for(PreviewRender::Csv, None).as_deref(),
            Some("text/plain; charset=utf-8")
        );
    }

    #[test]
    fn content_type_html_svg_pdf_fixed() {
        assert_eq!(
            content_type_for(PreviewRender::Html, None).as_deref(),
            Some("text/html; charset=utf-8")
        );
        assert_eq!(
            content_type_for(PreviewRender::Svg, None).as_deref(),
            Some("image/svg+xml")
        );
        assert_eq!(
            content_type_for(PreviewRender::Pdf, None).as_deref(),
            Some("application/pdf")
        );
    }

    #[test]
    fn content_type_media_uses_detected_mime() {
        assert_eq!(
            content_type_for(PreviewRender::Raster, Some("image/png")).as_deref(),
            Some("image/png")
        );
        assert_eq!(
            content_type_for(PreviewRender::Video, Some("video/mp4")).as_deref(),
            Some("video/mp4")
        );
        // None render → no token minted → no content type.
        assert!(content_type_for(PreviewRender::None, None).is_none());
    }

    #[test]
    fn document_render_classification() {
        for r in [
            PreviewRender::Html,
            PreviewRender::Svg,
            PreviewRender::Text,
            PreviewRender::Json,
            PreviewRender::Csv,
        ] {
            assert!(is_document_render(r), "{r:?} is a document");
        }
        for r in [
            PreviewRender::Raster,
            PreviewRender::Audio,
            PreviewRender::Video,
            PreviewRender::Pdf,
            PreviewRender::None,
        ] {
            assert!(!is_document_render(r), "{r:?} is not a document");
        }
    }

    // --- serve_request: the wire-level response posture --------------------

    fn req(token: &str, range: Option<&str>) -> Request<Vec<u8>> {
        req_with_origin(token, range, Some(APP_ORIGIN))
    }

    fn req_with_origin(token: &str, range: Option<&str>, origin: Option<&str>) -> Request<Vec<u8>> {
        let mut b = Request::builder().uri(format!("stream://localhost/{token}"));
        if let Some(r) = range {
            b = b.header(header::RANGE, r);
        }
        if let Some(o) = origin {
            b = b.header(header::ORIGIN, o);
        }
        b.body(Vec::new()).unwrap()
    }

    #[test]
    fn serve_full_sets_no_store_nosniff_and_content_type() {
        let opened = opened();
        let token = open(
            &opened,
            b"0123456789",
            PreviewRender::Raster,
            Some("image/png"),
        );
        let resp = serve_request(&opened, &req(&token, None));
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(resp.body(), b"0123456789");
        assert_eq!(resp.headers()[header::CACHE_CONTROL], "no-store");
        assert_eq!(resp.headers()["x-content-type-options"], "nosniff");
        assert_eq!(resp.headers()[header::CONTENT_TYPE], "image/png");
        assert_eq!(resp.headers()[header::ACCEPT_RANGES], "bytes");
        // CORS reflects the request's allowed origin exactly, never `*`.
        let acao = resp.headers()[header::ACCESS_CONTROL_ALLOW_ORIGIN]
            .to_str()
            .unwrap();
        assert_eq!(acao, APP_ORIGIN);
        assert_eq!(resp.headers()[header::VARY], "origin");
        // A non-document type carries no response CSP.
        assert!(!resp.headers().contains_key(header::CONTENT_SECURITY_POLICY));
    }

    #[test]
    fn serve_omits_cors_for_absent_or_disallowed_origin() {
        let opened = opened();
        let token = open(
            &opened,
            b"0123456789",
            PreviewRender::Raster,
            Some("image/png"),
        );

        // No Origin header at all: no CORS header echoed.
        let no_origin = serve_request(&opened, &req_with_origin(&token, None, None));
        assert_eq!(no_origin.status(), StatusCode::OK);
        assert!(!no_origin
            .headers()
            .contains_key(header::ACCESS_CONTROL_ALLOW_ORIGIN));

        // An arbitrary, non-allowlisted Origin is never reflected (no open CORS).
        let evil = serve_request(
            &opened,
            &req_with_origin(&token, None, Some("https://evil.example")),
        );
        assert!(!evil
            .headers()
            .contains_key(header::ACCESS_CONTROL_ALLOW_ORIGIN));
        assert!(!evil.headers().contains_key(header::VARY));
    }

    #[test]
    fn serve_range_is_206_with_content_range() {
        let opened = opened();
        let token = open(
            &opened,
            b"0123456789",
            PreviewRender::Video,
            Some("video/mp4"),
        );
        let resp = serve_request(&opened, &req(&token, Some("bytes=2-5")));
        assert_eq!(resp.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(resp.body(), b"2345");
        assert_eq!(resp.headers()[header::CONTENT_RANGE], "bytes 2-5/10");
        assert_eq!(resp.headers()[header::CONTENT_LENGTH], "4");
    }

    #[test]
    fn serve_unsatisfiable_range_is_416() {
        let opened = opened();
        let token = open(
            &opened,
            b"0123456789",
            PreviewRender::Audio,
            Some("audio/mpeg"),
        );
        let resp = serve_request(&opened, &req(&token, Some("bytes=1000-1001")));
        assert_eq!(resp.status(), StatusCode::RANGE_NOT_SATISFIABLE);
        assert_eq!(resp.headers()[header::CONTENT_RANGE], "bytes */10");
    }

    #[test]
    fn serve_document_carries_the_strict_response_csp() {
        let opened = opened();
        let token = open(&opened, b"<svg></svg>", PreviewRender::Svg, None);
        let resp = serve_request(&opened, &req(&token, None));
        assert_eq!(resp.status(), StatusCode::OK);
        // A full (non-Range) GET — exactly what the sandboxed preview iframe issues
        // — returns the COMPLETE document body with its detected Content-Type, so the
        // webview has real bytes to render (not an empty/mistyped response).
        assert_eq!(resp.body(), b"<svg></svg>");
        assert_eq!(resp.headers()[header::CONTENT_TYPE], "image/svg+xml");
        assert_eq!(
            resp.headers()[header::CONTENT_LENGTH],
            "<svg></svg>".len().to_string()
        );
        let csp = resp.headers()[header::CONTENT_SECURITY_POLICY]
            .to_str()
            .unwrap();
        assert_eq!(csp, DOCUMENT_RESPONSE_CSP);
        // The document CSP denies scripts and all network, and re-asserts sandbox.
        assert!(csp.contains("default-src 'none'"));
        assert!(csp.contains("sandbox"));
        assert!(!csp.contains("script-src 'self'"));
    }

    #[test]
    fn a_page_is_served_whole_and_as_it_is_shown() {
        let opened = opened();
        let page = "<html><link rel=preconnect href=//a.example><p>é";
        let token = open(&opened, page.as_bytes(), PreviewRender::Html, None);
        let resp = serve_request(&opened, &req(&token, Some("bytes=0-9")));
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(resp.body(), "<html><p>é".as_bytes());
        assert_eq!(
            resp.headers()[header::CONTENT_LENGTH],
            resp.body().len().to_string()
        );
        assert_eq!(resp.headers()["X-DNS-Prefetch-Control"], "off");
    }

    #[test]
    fn a_token_that_opens_nothing_is_404() {
        let opened = opened();
        open(&opened, b"x", PreviewRender::Text, None);
        let unknown = serve_request(&opened, &req(&"b".repeat(64), None));
        assert_eq!(unknown.status(), StatusCode::NOT_FOUND);
    }
}
