//! Magic-byte file-type detection over a decrypted plaintext head.
//!
//! The on-chain Label 309 record carries NO filename, MIME, or size — magic-byte
//! detection of the verified plaintext is the only trustworthy signal for both
//! (a) which extension to save the download as and (b) which preview renderer the
//! webview should mount. Both questions are answered from ONE detection pass so
//! the download path and the preview path can never disagree.
//!
//! Two orthogonal axes come out of detection:
//!
//!   - [`PreviewRender`] — how the webview should try to display the bytes
//!     (raster `<img>`, sandboxed `svg`/`html` iframe, `pdf` canvas, native
//!     `audio`/`video`, `text`/`json`/`csv`, or `None` = no inline renderer).
//!     Only browser-native formats get a non-`None` render; a HEIC image or an
//!     AVI video is a known format with no browser renderer, so it gets
//!     [`PreviewRender::None`] (download-only) rather than a broken media element.
//!
//!   - [`FileLabel`] — an honest human category for the affordance copy. A HEIC
//!     reports [`FileLabel::Image`] even though it cannot render inline; an
//!     `.xlsx` reports [`FileLabel::Spreadsheet`].
//!
//! Security contract (closed denylist): this module NEVER emits an executable,
//! installer, or script extension. Recognised native executables
//! (PE/ELF/Mach-O/Java class) and any unrecognised byte shape collapse to
//! `ext: ".bin"` with `is_denylisted = true`, which forces the
//! "Download anyway?" confirmation in the UI. The denylist is enforced by
//! absence: there is simply no branch that produces a dangerous extension.
//! Ambiguous OLE compound files (which back both `.doc`/`.xls`/`.ppt` AND `.msi`)
//! are deliberately left undetected so they fall to `.bin` rather than be
//! mislabelled.

use zeroize::Zeroizing;

/// How the webview should attempt to display the decrypted bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreviewRender {
    /// Browser-renderable raster image (`<img>`).
    Raster,
    /// SVG, shown as an image, in which nothing runs and nothing is loaded.
    Svg,
    /// HTML, rendered inside a script-disabled sandboxed iframe.
    Html,
    /// PDF, rendered to canvas by a script-disabled PDF.js.
    Pdf,
    /// Browser-playable audio (`<audio>`).
    Audio,
    /// Browser-playable video (`<video>`).
    Video,
    /// Plain text, rendered inside a sandboxed iframe served `text/plain`.
    Text,
    /// JSON, rendered as text.
    Json,
    /// CSV, rendered as text.
    Csv,
    /// Too large to be shown as a whole (download-only).
    TooLarge,
    /// No inline renderer (download-only).
    None,
}

/// An honest human category for the affordance / preview-unavailable copy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileLabel {
    /// An image (renderable or not).
    Image,
    /// Audio.
    Audio,
    /// Video.
    Video,
    /// A PDF document.
    Pdf,
    /// A word-processing or rich document.
    Document,
    /// A spreadsheet.
    Spreadsheet,
    /// A presentation.
    Presentation,
    /// An archive / compressed container.
    Archive,
    /// A native executable (always denylisted).
    Executable,
    /// Plain text.
    Text,
    /// Structured binary or data.
    Data,
    /// Unrecognised bytes (always denylisted).
    Unknown,
}

/// The detection outcome: the safe extension, MIME, renderer, label, and the
/// denylist flag — the single source for both the saved-file name and the
/// preview renderer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetectedFileType {
    /// Safe, denylist-filtered extension, including the leading dot.
    pub ext: String,
    /// Canonical MIME type, or `None` when the format has no stable MIME.
    pub mime: Option<String>,
    /// How the webview should attempt to display the bytes.
    pub render: PreviewRender,
    /// Honest human category for the affordance + preview-unavailable copy.
    pub label: FileLabel,
    /// `true` ⟺ `ext == ".bin"` — the bytes are an executable or completely
    /// unrecognised, so the UI must confirm before downloading. Never `true` for
    /// a recognised, safely-extensioned format.
    pub is_denylisted: bool,
}

impl DetectedFileType {
    fn new(ext: &str, mime: Option<&str>, render: PreviewRender, label: FileLabel) -> Self {
        Self {
            ext: ext.to_string(),
            mime: mime.map(str::to_string),
            render,
            label,
            is_denylisted: false,
        }
    }
}

/// A native executable: denylisted, no renderer.
fn executable() -> DetectedFileType {
    DetectedFileType {
        ext: ".bin".to_string(),
        mime: None,
        render: PreviewRender::None,
        label: FileLabel::Executable,
        is_denylisted: true,
    }
}

/// Unrecognised bytes: denylisted, no renderer.
fn unknown() -> DetectedFileType {
    DetectedFileType {
        ext: ".bin".to_string(),
        mime: None,
        render: PreviewRender::None,
        label: FileLabel::Unknown,
        is_denylisted: true,
    }
}

/// Bytes beyond this offset never participate in detection. The deepest probe is
/// the TAR `ustar` magic at offset 257 and the OOXML/ODF part-name sniff at ~512;
/// 4 KiB leaves generous headroom while guaranteeing detection stays O(1)
/// regardless of plaintext size (decrypted files can be multiple GiB).
pub const DETECT_HEAD_BYTES: usize = 4096;

const UTF8_BOM: &[u8] = &[0xef, 0xbb, 0xbf];

/// MPEG-1/2 audio frame-sync second byte: the 11-bit sync word is shared, but the
/// layer + version bits pin a real MP3 frame to this set. ADTS AAC uses 0xF1/0xF9
/// (handled separately) and never collides with these.
const MP3_SYNC_BYTES: &[u8] = &[0xfb, 0xfa, 0xf3, 0xf2];
const AAC_ADTS_SYNC_BYTES: &[u8] = &[0xf1, 0xf9];

fn starts_with(buf: &[u8], prefix: &[u8]) -> bool {
    buf.len() >= prefix.len() && &buf[..prefix.len()] == prefix
}

fn bytes_at_equal(buf: &[u8], offset: usize, expected: &[u8]) -> bool {
    buf.len() >= offset + expected.len() && &buf[offset..offset + expected.len()] == expected
}

/// The ASCII text at `[offset, offset+length)`, or empty if out of range. Bytes
/// are read verbatim (each byte → one char), matching the web port's
/// `String.fromCharCode` semantics.
fn ascii_at(buf: &[u8], offset: usize, length: usize) -> String {
    if buf.len() < offset + length {
        return String::new();
    }
    buf[offset..offset + length]
        .iter()
        .map(|&b| b as char)
        .collect()
}

/// Whether `needle` (ASCII) appears anywhere in `buf[..limit]`.
fn contains_ascii_within(buf: &[u8], needle: &str, limit: usize) -> bool {
    let end = buf.len().min(limit);
    let n = needle.as_bytes();
    if n.is_empty() || end < n.len() {
        return false;
    }
    buf[..end].windows(n.len()).any(|w| w == n)
}

/// RIFF container: "RIFF" at offset 0, a 4-byte form-type tag at offset 8.
fn riff_form_type(buf: &[u8]) -> Option<String> {
    if !starts_with(buf, b"RIFF") || buf.len() < 12 {
        return None;
    }
    Some(ascii_at(buf, 8, 4))
}

/// ISO Base Media File Format: a box whose type is "ftyp" sits at offset 4, with
/// the 4-byte major brand at offset 8. The single `ftyp` family backs MP4, MOV,
/// M4A, M4V, HEIC/HEIF, AVIF, and 3GP — the brand disambiguates.
fn ftyp_brand(buf: &[u8]) -> Option<String> {
    if !bytes_at_equal(buf, 4, b"ftyp") || buf.len() < 12 {
        return None;
    }
    Some(ascii_at(buf, 8, 4))
}

fn detect_ftyp(brand: &str) -> DetectedFileType {
    let b = brand.trim_end();
    // HEIF/HEIC image brands.
    if ["heic", "heix", "heim", "heis", "hevc", "hevx"].contains(&b) {
        return DetectedFileType::new(
            ".heic",
            Some("image/heic"),
            PreviewRender::None,
            FileLabel::Image,
        );
    }
    if ["mif1", "msf1", "heif"].contains(&b) {
        return DetectedFileType::new(
            ".heif",
            Some("image/heif"),
            PreviewRender::None,
            FileLabel::Image,
        );
    }
    // AVIF — modern browsers render it inline.
    if b == "avif" || b == "avis" {
        return DetectedFileType::new(
            ".avif",
            Some("image/avif"),
            PreviewRender::Raster,
            FileLabel::Image,
        );
    }
    // QuickTime movie.
    if b == "qt" {
        return DetectedFileType::new(
            ".mov",
            Some("video/quicktime"),
            PreviewRender::Video,
            FileLabel::Video,
        );
    }
    // iTunes audio containers.
    if ["M4A", "M4B", "M4P"].contains(&b) {
        return DetectedFileType::new(
            ".m4a",
            Some("audio/mp4"),
            PreviewRender::Audio,
            FileLabel::Audio,
        );
    }
    if b == "M4V" {
        return DetectedFileType::new(
            ".m4v",
            Some("video/x-m4v"),
            PreviewRender::Video,
            FileLabel::Video,
        );
    }
    // 3GPP / 3GPP2 — known mobile-video container with no reliable desktop
    // browser renderer, so download-only.
    if b.starts_with("3g") {
        return DetectedFileType::new(
            ".3gp",
            Some("video/3gpp"),
            PreviewRender::None,
            FileLabel::Video,
        );
    }
    // Everything else carrying an `ftyp` box is an MP4-family video. Defaulting
    // an unknown brand to MP4 is safe because the bytes are demonstrably ISO-BMFF.
    DetectedFileType::new(
        ".mp4",
        Some("video/mp4"),
        PreviewRender::Video,
        FileLabel::Video,
    )
}

/// The bytes a UTF-16 text starts with. A webview that meets them decodes the text
/// as UTF-16, whatever charset the response declares.
const UTF16_BOMS: [&[u8]; 2] = [&[0xff, 0xfe], &[0xfe, 0xff]];

/// The head as text, if it is text: UTF-8 in any script, UTF-16 with its byte order
/// mark, or an unknown 8-bit encoding of a mostly ASCII text.
///
/// The head may end in the middle of a character, so an incomplete last one does not
/// count against it.
fn text_head(head: &[u8]) -> Option<Zeroizing<String>> {
    // Decrypted text, so it is wiped, and has room enough from the start not to leave
    // copies behind while it grows.
    let mut text = Zeroizing::new(String::with_capacity(head.len() * 3));
    if let Some(bom) = UTF16_BOMS.iter().find(|bom| starts_with(head, bom)) {
        let (units, _) = head[bom.len()..].as_chunks::<2>();
        let units = units.iter().map(|unit| {
            if bom[0] == 0xff {
                u16::from_le_bytes(*unit)
            } else {
                u16::from_be_bytes(*unit)
            }
        });
        let mut decoded = char::decode_utf16(units).peekable();
        while let Some(unit) = decoded.next() {
            match unit {
                Ok(c) => text.push(c),
                Err(_) if decoded.peek().is_none() => {}
                Err(_) => return None,
            }
        }
    } else {
        let head = strip_bom(head);
        match std::str::from_utf8(head) {
            Ok(whole) => text.push_str(whole),
            Err(e) if e.error_len().is_none() => {
                text.push_str(std::str::from_utf8(&head[..e.valid_up_to()]).ok()?);
            }
            Err(_) => {
                let ascii = head.iter().filter(|b| b.is_ascii()).count();
                if !mostly(ascii, head.len()) {
                    return None;
                }
                for chunk in head.utf8_chunks() {
                    text.push_str(chunk.valid());
                    if !chunk.invalid().is_empty() {
                        text.push(char::REPLACEMENT_CHARACTER);
                    }
                }
            }
        }
    }
    let total = text.chars().count();
    let readable = text
        .chars()
        .filter(|c| !c.is_control() || matches!(c, '\t' | '\n' | '\r'))
        .count();
    (total > 0 && mostly(readable, total)).then_some(text)
}

/// At least 95 percent.
fn mostly(part: usize, total: usize) -> bool {
    part * 100 >= total * 95
}

/// Whether `text` is a table: at least two rows with the same number of separators,
/// not counting what is inside quotes.
///
/// Prose has commas, code has semicolons and indents with tabs. What sets a table
/// apart is that its separators stand between cells: some are followed by a cell at
/// once, and some row has a cell before the first one.
fn is_table(text: &str) -> bool {
    [',', ';', '\t'].into_iter().any(|separator| {
        let mut rows = Vec::new();
        let (mut before_a_cell, mut after_a_cell) = (false, false);
        let mut quoted = false;
        // The number of separators in the row, and its last character.
        let mut row = (0, None);
        for c in text.chars().filter(|c| *c != '\r') {
            if c == '\n' && !quoted {
                if row.1.is_some() {
                    rows.push(row.0);
                }
                row = (0, None);
                continue;
            }
            if c == '"' {
                quoted = !quoted;
            }
            if c == separator && !quoted {
                row.0 += 1;
                after_a_cell |= row.1.is_some_and(|last| last != separator);
            } else {
                before_a_cell |= row.1 == Some(separator) && !c.is_whitespace();
            }
            row.1 = Some(c);
        }
        // The head may end inside a row, so an unfinished one is compared only if a
        // table could not be told without it.
        if rows.len() == 1 && row.1.is_some() {
            rows.push(row.0);
        }
        rows.len() >= 2
            && rows[0] > 0
            && rows.iter().all(|separators| *separators == rows[0])
            && before_a_cell
            && after_a_cell
    })
}

fn strip_bom(buf: &[u8]) -> &[u8] {
    if starts_with(buf, UTF8_BOM) {
        &buf[UTF8_BOM.len()..]
    } else {
        buf
    }
}

/// Decode the head as lossy UTF-8 (BOM-stripped, leading whitespace trimmed) for
/// the text-shape sniffs. Lossy decode matches the web's non-fatal `TextDecoder`.
fn decode_head(buf: &[u8]) -> String {
    let slice = strip_bom(buf);
    let limit = slice.len().min(1024);
    String::from_utf8_lossy(&slice[..limit])
        .trim_start()
        .to_string()
}

/// SVG sniff: an `<svg` root, optionally after an XML prolog and comments.
fn looks_like_svg(head: &str) -> bool {
    if head.is_empty() {
        return false;
    }
    let lower = head.to_ascii_lowercase();
    // `<svg` at the very start.
    if lower.starts_with("<svg") && svg_root_char_ok(&lower, "<svg".len()) {
        return true;
    }
    // `<?xml … ?>` then (optional comments) then `<svg`.
    if let Some(rest) = lower.strip_prefix("<?xml") {
        if let Some(after_prolog) = rest.find("?>").map(|i| &rest[i + 2..]) {
            let trimmed = skip_xml_comments(after_prolog.trim_start());
            if trimmed.starts_with("<svg") && svg_root_char_ok(trimmed, "<svg".len()) {
                return true;
            }
        }
    }
    false
}

/// After `<svg`, the next char must be whitespace or `>` (so `<svgfoo` is not a
/// match) — mirrors the web regex's `<svg[\s>]`, which requires a following char.
/// A head that ends exactly at `<svg` (no following byte) does NOT match: the
/// regex needs the `[\s>]`, so an absent char is a non-match, not a match.
fn svg_root_char_ok(s: &str, after: usize) -> bool {
    match s.as_bytes().get(after) {
        None => false,
        Some(&c) => c == b'>' || (c as char).is_ascii_whitespace(),
    }
}

/// Skip a run of leading `<!-- … -->` XML comments (each followed by whitespace).
fn skip_xml_comments(mut s: &str) -> &str {
    loop {
        let t = s.trim_start();
        if let Some(rest) = t.strip_prefix("<!--") {
            if let Some(end) = rest.find("-->") {
                s = &rest[end + 3..];
                continue;
            }
        }
        return t;
    }
}

/// HTML sniff: a `<!doctype html` or `<html` root.
fn looks_like_html(head: &str) -> bool {
    if head.is_empty() {
        return false;
    }
    let lower = head.to_ascii_lowercase();
    if let Some(rest) = lower.strip_prefix("<!doctype") {
        // `<!doctype` then whitespace then `html` then a word boundary.
        let rest = rest.trim_start();
        if let Some(after) = rest.strip_prefix("html") {
            return after
                .as_bytes()
                .first()
                .is_none_or(|&c| !c.is_ascii_alphanumeric());
        }
        return false;
    }
    lower.starts_with("<html") && {
        // As with `<svg`, the web regex requires a `[\s>]` after `<html`, so a
        // head that ends exactly at `<html` (no following char) is a non-match.
        match lower.as_bytes().get("<html".len()) {
            None => false,
            Some(&c) => c == b'>' || (c as char).is_ascii_whitespace(),
        }
    }
}

/// XML sniff: an `<?xml` prolog start (followed by whitespace or `>`).
fn looks_like_xml(head: &str) -> bool {
    let lower = head.to_ascii_lowercase();
    lower.starts_with("<?xml")
        && match lower.as_bytes().get("<?xml".len()) {
            None => true,
            Some(&c) => c == b'>' || (c as char).is_ascii_whitespace(),
        }
}

/// OOXML / OpenDocument / EPUB all share the ZIP `PK\x03\x04` magic. The caller
/// has confirmed that magic; here we sniff the first 512 bytes to disambiguate.
/// OpenDocument and EPUB store an uncompressed `mimetype` entry as the FIRST
/// archive member, so the canonical MIME string sits in clear bytes near the
/// start. OOXML has no such marker, so we fall back to the part-name prefixes.
fn detect_zip_subtype(buf: &[u8]) -> DetectedFileType {
    const SNIFF: usize = 512;

    if contains_ascii_within(buf, "application/vnd.oasis.opendocument.text", SNIFF) {
        return DetectedFileType::new(
            ".odt",
            Some("application/vnd.oasis.opendocument.text"),
            PreviewRender::None,
            FileLabel::Document,
        );
    }
    if contains_ascii_within(buf, "application/vnd.oasis.opendocument.spreadsheet", SNIFF) {
        return DetectedFileType::new(
            ".ods",
            Some("application/vnd.oasis.opendocument.spreadsheet"),
            PreviewRender::None,
            FileLabel::Spreadsheet,
        );
    }
    if contains_ascii_within(
        buf,
        "application/vnd.oasis.opendocument.presentation",
        SNIFF,
    ) {
        return DetectedFileType::new(
            ".odp",
            Some("application/vnd.oasis.opendocument.presentation"),
            PreviewRender::None,
            FileLabel::Presentation,
        );
    }
    if contains_ascii_within(buf, "application/epub+zip", SNIFF) {
        return DetectedFileType::new(
            ".epub",
            Some("application/epub+zip"),
            PreviewRender::None,
            FileLabel::Document,
        );
    }

    // OOXML part-name prefixes.
    if contains_ascii_within(buf, "word/", SNIFF) {
        return DetectedFileType::new(
            ".docx",
            Some("application/vnd.openxmlformats-officedocument.wordprocessingml.document"),
            PreviewRender::None,
            FileLabel::Document,
        );
    }
    if contains_ascii_within(buf, "xl/", SNIFF) {
        return DetectedFileType::new(
            ".xlsx",
            Some("application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"),
            PreviewRender::None,
            FileLabel::Spreadsheet,
        );
    }
    if contains_ascii_within(buf, "ppt/", SNIFF) {
        return DetectedFileType::new(
            ".pptx",
            Some("application/vnd.openxmlformats-officedocument.presentationml.presentation"),
            PreviewRender::None,
            FileLabel::Presentation,
        );
    }

    DetectedFileType::new(
        ".zip",
        Some("application/zip"),
        PreviewRender::None,
        FileLabel::Archive,
    )
}

/// Detect a decrypted blob's type from its first 4 KiB. Reads only the head, so
/// detection is O(1) regardless of plaintext size.
#[must_use]
pub fn detect_file_type(input: &[u8]) -> DetectedFileType {
    let bytes = if input.len() > DETECT_HEAD_BYTES {
        &input[..DETECT_HEAD_BYTES]
    } else {
        input
    };

    // ---- Raster images (browser-renderable) ----
    if starts_with(bytes, &[0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]) {
        return DetectedFileType::new(
            ".png",
            Some("image/png"),
            PreviewRender::Raster,
            FileLabel::Image,
        );
    }
    if starts_with(bytes, &[0xff, 0xd8, 0xff]) {
        return DetectedFileType::new(
            ".jpg",
            Some("image/jpeg"),
            PreviewRender::Raster,
            FileLabel::Image,
        );
    }
    if starts_with(bytes, b"GIF87a") || starts_with(bytes, b"GIF89a") {
        return DetectedFileType::new(
            ".gif",
            Some("image/gif"),
            PreviewRender::Raster,
            FileLabel::Image,
        );
    }
    // BMP: "BM" then a 4-byte file size then 4 reserved bytes that are zero in
    // every real bitmap. The reserved-zero check rejects ordinary text starting
    // with "BM".
    if starts_with(bytes, b"BM") && bytes_at_equal(bytes, 6, &[0x00, 0x00, 0x00, 0x00]) {
        return DetectedFileType::new(
            ".bmp",
            Some("image/bmp"),
            PreviewRender::Raster,
            FileLabel::Image,
        );
    }
    // ICO: reserved 0x0000, type 0x0001 (icon), and at least one image.
    if starts_with(bytes, &[0x00, 0x00, 0x01, 0x00])
        && u16::from(*bytes.get(4).unwrap_or(&0)) + u16::from(*bytes.get(5).unwrap_or(&0)) > 0
    {
        return DetectedFileType::new(
            ".ico",
            Some("image/x-icon"),
            PreviewRender::Raster,
            FileLabel::Image,
        );
    }

    // ---- RIFF family (WebP image / WAV audio / AVI video) ----
    if let Some(riff) = riff_form_type(bytes) {
        match riff.as_str() {
            "WEBP" => {
                return DetectedFileType::new(
                    ".webp",
                    Some("image/webp"),
                    PreviewRender::Raster,
                    FileLabel::Image,
                )
            }
            "WAVE" => {
                return DetectedFileType::new(
                    ".wav",
                    Some("audio/wav"),
                    PreviewRender::Audio,
                    FileLabel::Audio,
                )
            }
            // No browser plays AVI natively, so download-only.
            "AVI " => {
                return DetectedFileType::new(
                    ".avi",
                    Some("video/x-msvideo"),
                    PreviewRender::None,
                    FileLabel::Video,
                )
            }
            _ => {}
        }
    }

    // ---- ISO Base Media (MP4 / MOV / M4A / HEIC / AVIF / 3GP) ----
    if let Some(brand) = ftyp_brand(bytes) {
        return detect_ftyp(&brand);
    }

    // ---- Non-renderable images ----
    // TIFF (little- and big-endian byte orders).
    if starts_with(bytes, &[0x49, 0x49, 0x2a, 0x00])
        || starts_with(bytes, &[0x4d, 0x4d, 0x00, 0x2a])
    {
        return DetectedFileType::new(
            ".tiff",
            Some("image/tiff"),
            PreviewRender::None,
            FileLabel::Image,
        );
    }
    // JPEG XL — bare codestream (FF 0A) and ISO-BMFF container form.
    if starts_with(bytes, &[0xff, 0x0a])
        || starts_with(
            bytes,
            &[
                0x00, 0x00, 0x00, 0x0c, 0x4a, 0x58, 0x4c, 0x20, 0x0d, 0x0a, 0x87, 0x0a,
            ],
        )
    {
        return DetectedFileType::new(
            ".jxl",
            Some("image/jxl"),
            PreviewRender::None,
            FileLabel::Image,
        );
    }
    // Photoshop document ("8BPS").
    if starts_with(bytes, b"8BPS") {
        return DetectedFileType::new(
            ".psd",
            Some("image/vnd.adobe.photoshop"),
            PreviewRender::None,
            FileLabel::Image,
        );
    }

    // ---- PDF ----
    if starts_with(bytes, b"%PDF") {
        return DetectedFileType::new(
            ".pdf",
            Some("application/pdf"),
            PreviewRender::Pdf,
            FileLabel::Pdf,
        );
    }

    // ---- Audio ----
    if starts_with(bytes, b"ID3") {
        return DetectedFileType::new(
            ".mp3",
            Some("audio/mpeg"),
            PreviewRender::Audio,
            FileLabel::Audio,
        );
    }
    if bytes.first() == Some(&0xff)
        && bytes
            .get(1)
            .is_some_and(|b| AAC_ADTS_SYNC_BYTES.contains(b))
    {
        return DetectedFileType::new(
            ".aac",
            Some("audio/aac"),
            PreviewRender::Audio,
            FileLabel::Audio,
        );
    }
    if bytes.first() == Some(&0xff) && bytes.get(1).is_some_and(|b| MP3_SYNC_BYTES.contains(b)) {
        return DetectedFileType::new(
            ".mp3",
            Some("audio/mpeg"),
            PreviewRender::Audio,
            FileLabel::Audio,
        );
    }
    if starts_with(bytes, b"fLaC") {
        return DetectedFileType::new(
            ".flac",
            Some("audio/flac"),
            PreviewRender::Audio,
            FileLabel::Audio,
        );
    }
    if starts_with(bytes, b"OggS") {
        return DetectedFileType::new(
            ".ogg",
            Some("audio/ogg"),
            PreviewRender::Audio,
            FileLabel::Audio,
        );
    }
    // AIFF: "FORM" then "AIFF" at offset 8. No reliable cross-browser renderer.
    if starts_with(bytes, b"FORM") && ascii_at(bytes, 8, 4) == "AIFF" {
        return DetectedFileType::new(
            ".aiff",
            Some("audio/aiff"),
            PreviewRender::None,
            FileLabel::Audio,
        );
    }
    // Standard MIDI ("MThd"). Browsers do not synthesise MIDI, so download-only.
    if starts_with(bytes, b"MThd") {
        return DetectedFileType::new(
            ".mid",
            Some("audio/midi"),
            PreviewRender::None,
            FileLabel::Audio,
        );
    }

    // ---- Video (non-ISO-BMFF containers) ----
    // Matroska / WebM share the EBML signature; both report `.webm` + WebM MIME.
    if starts_with(bytes, &[0x1a, 0x45, 0xdf, 0xa3]) {
        return DetectedFileType::new(
            ".webm",
            Some("video/webm"),
            PreviewRender::Video,
            FileLabel::Video,
        );
    }
    if starts_with(bytes, &[0x46, 0x4c, 0x56, 0x01]) {
        return DetectedFileType::new(
            ".flv",
            Some("video/x-flv"),
            PreviewRender::None,
            FileLabel::Video,
        );
    }
    // MPEG-1/2 program stream / video sequence header.
    if starts_with(bytes, &[0x00, 0x00, 0x01, 0xba])
        || starts_with(bytes, &[0x00, 0x00, 0x01, 0xb3])
    {
        return DetectedFileType::new(
            ".mpg",
            Some("video/mpeg"),
            PreviewRender::None,
            FileLabel::Video,
        );
    }
    // ASF / WMV / WMA container GUID.
    if starts_with(bytes, &[0x30, 0x26, 0xb2, 0x75, 0x8e, 0x66, 0xcf, 0x11]) {
        return DetectedFileType::new(
            ".wmv",
            Some("video/x-ms-wmv"),
            PreviewRender::None,
            FileLabel::Video,
        );
    }

    // ---- Documents ----
    if starts_with(bytes, &[0x7b, 0x5c, 0x72, 0x74, 0x66]) {
        return DetectedFileType::new(
            ".rtf",
            Some("application/rtf"),
            PreviewRender::None,
            FileLabel::Document,
        );
    }

    // ---- Archives ----
    // ZIP local-file header. Disambiguate OOXML/ODF/EPUB before the bare archive.
    if starts_with(bytes, &[0x50, 0x4b, 0x03, 0x04]) {
        return detect_zip_subtype(bytes);
    }
    // Empty / spanned ZIP central-directory markers — still a ZIP.
    if starts_with(bytes, &[0x50, 0x4b, 0x05, 0x06])
        || starts_with(bytes, &[0x50, 0x4b, 0x07, 0x08])
    {
        return DetectedFileType::new(
            ".zip",
            Some("application/zip"),
            PreviewRender::None,
            FileLabel::Archive,
        );
    }
    if starts_with(bytes, &[0x52, 0x61, 0x72, 0x21, 0x1a, 0x07]) {
        return DetectedFileType::new(
            ".rar",
            Some("application/vnd.rar"),
            PreviewRender::None,
            FileLabel::Archive,
        );
    }
    if starts_with(bytes, &[0x37, 0x7a, 0xbc, 0xaf, 0x27, 0x1c]) {
        return DetectedFileType::new(
            ".7z",
            Some("application/x-7z-compressed"),
            PreviewRender::None,
            FileLabel::Archive,
        );
    }
    if starts_with(bytes, &[0x1f, 0x8b]) {
        return DetectedFileType::new(
            ".gz",
            Some("application/gzip"),
            PreviewRender::None,
            FileLabel::Archive,
        );
    }
    // BZIP2: "BZh" then a block-size digit '1'..'9'.
    if starts_with(bytes, b"BZh") && bytes.get(3).is_some_and(|&b| (0x31..=0x39).contains(&b)) {
        return DetectedFileType::new(
            ".bz2",
            Some("application/x-bzip2"),
            PreviewRender::None,
            FileLabel::Archive,
        );
    }
    if starts_with(bytes, &[0xfd, 0x37, 0x7a, 0x58, 0x5a, 0x00]) {
        return DetectedFileType::new(
            ".xz",
            Some("application/x-xz"),
            PreviewRender::None,
            FileLabel::Archive,
        );
    }
    if starts_with(bytes, &[0x28, 0xb5, 0x2f, 0xfd]) {
        return DetectedFileType::new(
            ".zst",
            Some("application/zstd"),
            PreviewRender::None,
            FileLabel::Archive,
        );
    }
    if starts_with(bytes, &[0x04, 0x22, 0x4d, 0x18]) {
        return DetectedFileType::new(
            ".lz4",
            Some("application/x-lz4"),
            PreviewRender::None,
            FileLabel::Archive,
        );
    }
    if bytes_at_equal(bytes, 257, b"ustar") {
        return DetectedFileType::new(
            ".tar",
            Some("application/x-tar"),
            PreviewRender::None,
            FileLabel::Archive,
        );
    }

    // ---- Executables (denylisted → `.bin`) ----
    // PE (Windows), ELF (Linux), Mach-O thin (4 byte orders), Mach-O fat / Java
    // class (0xCAFEBABE — shared magic; either way an executable artefact).
    if starts_with(bytes, &[0x4d, 0x5a]) // MZ — PE
        || starts_with(bytes, &[0x7f, 0x45, 0x4c, 0x46]) // ELF
        || starts_with(bytes, &[0xcf, 0xfa, 0xed, 0xfe])
        || starts_with(bytes, &[0xce, 0xfa, 0xed, 0xfe])
        || starts_with(bytes, &[0xfe, 0xed, 0xfa, 0xce])
        || starts_with(bytes, &[0xfe, 0xed, 0xfa, 0xcf])
        || starts_with(bytes, &[0xca, 0xfe, 0xba, 0xbe])
    {
        return executable();
    }

    // ---- Structured binary data ----
    // WebAssembly ("\0asm").
    if starts_with(bytes, &[0x00, 0x61, 0x73, 0x6d]) {
        return DetectedFileType::new(
            ".wasm",
            Some("application/wasm"),
            PreviewRender::None,
            FileLabel::Data,
        );
    }
    // SQLite 3 database header.
    if ascii_at(bytes, 0, 16) == "SQLite format 3\0" {
        return DetectedFileType::new(
            ".sqlite",
            Some("application/vnd.sqlite3"),
            PreviewRender::None,
            FileLabel::Data,
        );
    }

    // ---- Text-shaped formats ----
    let head = decode_head(bytes);
    if looks_like_svg(&head) {
        return DetectedFileType::new(
            ".svg",
            Some("image/svg+xml"),
            PreviewRender::Svg,
            FileLabel::Image,
        );
    }
    if looks_like_html(&head) {
        return DetectedFileType::new(
            ".html",
            Some("text/html"),
            PreviewRender::Html,
            FileLabel::Document,
        );
    }
    if looks_like_xml(&head) {
        return DetectedFileType::new(
            ".xml",
            Some("application/xml"),
            PreviewRender::Text,
            FileLabel::Data,
        );
    }
    let after_bom = strip_bom(bytes);
    match after_bom.first() {
        Some(0x7b) | Some(0x5b) => {
            return DetectedFileType::new(
                ".json",
                Some("application/json"),
                PreviewRender::Json,
                FileLabel::Data,
            )
        }
        _ => {}
    }
    if let Some(text) = text_head(bytes) {
        if is_table(&text) {
            return DetectedFileType::new(
                ".csv",
                Some("text/csv"),
                PreviewRender::Csv,
                FileLabel::Data,
            );
        }
        return DetectedFileType::new(
            ".txt",
            Some("text/plain"),
            PreviewRender::Text,
            FileLabel::Text,
        );
    }

    unknown()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The render kind and the extension must agree across the whole taxonomy:
    /// a renderer that disagrees with the saved extension is exactly the split
    /// the single-pass detector exists to prevent.
    fn render_matches_ext(d: &DetectedFileType) -> bool {
        match d.render {
            PreviewRender::Raster => {
                matches!(
                    d.ext.as_str(),
                    ".png" | ".jpg" | ".gif" | ".bmp" | ".ico" | ".webp" | ".avif"
                )
            }
            PreviewRender::Svg => d.ext == ".svg",
            PreviewRender::Html => d.ext == ".html",
            PreviewRender::Pdf => d.ext == ".pdf",
            PreviewRender::Audio => {
                matches!(
                    d.ext.as_str(),
                    ".wav" | ".mp3" | ".aac" | ".flac" | ".ogg" | ".m4a"
                )
            }
            PreviewRender::Video => {
                matches!(d.ext.as_str(), ".mp4" | ".mov" | ".m4v" | ".webm")
            }
            PreviewRender::Text => matches!(d.ext.as_str(), ".txt" | ".xml"),
            PreviewRender::Json => d.ext == ".json",
            PreviewRender::Csv => d.ext == ".csv",
            PreviewRender::TooLarge | PreviewRender::None => true,
        }
    }

    #[test]
    fn png_is_raster_image() {
        let d = detect_file_type(&[0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0, 0]);
        assert_eq!(d.ext, ".png");
        assert_eq!(d.render, PreviewRender::Raster);
        assert_eq!(d.label, FileLabel::Image);
        assert!(!d.is_denylisted);
        assert!(render_matches_ext(&d));
    }

    #[test]
    fn pdf_is_pdf_render() {
        let d = detect_file_type(b"%PDF-1.7\n%...");
        assert_eq!(d.ext, ".pdf");
        assert_eq!(d.render, PreviewRender::Pdf);
        assert!(render_matches_ext(&d));
    }

    #[test]
    fn svg_is_shown_as_an_image_and_not_as_text() {
        let d = detect_file_type(b"<svg xmlns=\"http://www.w3.org/2000/svg\"></svg>");
        assert_eq!(d.ext, ".svg");
        assert_eq!(d.render, PreviewRender::Svg);
        assert_eq!(d.label, FileLabel::Image);
        assert!(render_matches_ext(&d));
    }

    #[test]
    fn svg_after_xml_prolog_and_comment() {
        let d = detect_file_type(b"<?xml version=\"1.0\"?>\n<!-- a comment -->\n<svg></svg>");
        assert_eq!(d.render, PreviewRender::Svg);
    }

    #[test]
    fn truncated_svg_tag_is_not_detected_as_svg() {
        // The web regex requires `<svg[\s>]`, so a head that ends exactly at
        // `<svg` (no following char) must NOT detect as SVG — it falls through to
        // the generic text-shape sniff (`.txt`), never `.svg`/`PreviewRender::Svg`.
        let d = detect_file_type(b"<svg");
        assert_ne!(d.render, PreviewRender::Svg);
        assert_ne!(d.ext, ".svg");
        // Likewise `<svgfoo` (a non-`[\s>]` next char) is not SVG.
        assert_ne!(detect_file_type(b"<svgfoo").render, PreviewRender::Svg);
    }

    #[test]
    fn truncated_html_tag_is_not_detected_as_html() {
        // Same `[\s>]`-after rule for `<html`: a head ending exactly at `<html`
        // does not detect as HTML.
        let d = detect_file_type(b"<html");
        assert_ne!(d.render, PreviewRender::Html);
        assert_ne!(d.ext, ".html");
    }

    #[test]
    fn html_renders_in_sandbox() {
        let d = detect_file_type(b"<!DOCTYPE html><html><body></body></html>");
        assert_eq!(d.ext, ".html");
        assert_eq!(d.render, PreviewRender::Html);
        assert!(render_matches_ext(&d));
    }

    #[test]
    fn a_page_in_another_encoding_is_not_shown_as_a_page() {
        // A mark at its beginning would make the webview read it as that, and not as the
        // UTF-8 it is served as.
        let page = "<!DOCTYPE html><html><body></body></html>";
        let units = || std::iter::once(0xfeff).chain(page.encode_utf16());
        let little: Vec<u8> = units().flat_map(u16::to_le_bytes).collect();
        let big: Vec<u8> = units().flat_map(u16::to_be_bytes).collect();
        let marked = |mark: &[u8]| [mark, page.as_bytes()].concat();
        for bytes in [little, big, marked(&[0xff, 0xfe]), marked(&[0xfe, 0xff])] {
            assert_ne!(detect_file_type(&bytes).render, PreviewRender::Html);
        }
    }

    #[test]
    fn json_object_and_array() {
        assert_eq!(detect_file_type(b"{\"a\":1}").render, PreviewRender::Json);
        assert_eq!(detect_file_type(b"[1,2,3]").render, PreviewRender::Json);
    }

    #[test]
    fn a_table_is_csv_whatever_its_separator_and_script() {
        for table in [
            "a,b,c\n1,2,3\n4,5,6\n",
            "a,b\r\n1,2",
            "Имя;Город\r\nАнна;Омск\r\nПётр;Тверь\r\n",
            "名前\t年齢\n花子\t31\n",
            "name,note\nAnna,\"one, two\nthree\"\nPeter,none\n",
        ] {
            let d = detect_file_type(table.as_bytes());
            assert_eq!(d.ext, ".csv", "{table}");
            assert_eq!(d.render, PreviewRender::Csv);
        }
    }

    #[test]
    fn prose_and_code_are_not_tables() {
        for text in [
            "First, a sentence, with commas, of course.\nThen another one, shorter.\n",
            "Во-первых, это текст, а не таблица.\nВо-вторых, в нём много запятых, как всегда.\n",
            "let a = 1;\nlet b = 2;\nlet c = 3;\n",
            "\tone\n\ttwo\n\tthree\n",
        ] {
            assert_eq!(detect_file_type(text.as_bytes()).ext, ".txt", "{text}");
        }
    }

    #[test]
    fn text_in_any_script_is_text() {
        for text in [
            "Привет, мир. Это обычное письмо.",
            "これは普通の文章です。",
            "这是一段普通的文字。",
            "이것은 평범한 글입니다.",
            "Größe, façade, señor",
            "مرحبا بالعالم",
            "🙂",
        ] {
            let d = detect_file_type(text.as_bytes());
            assert_eq!(d.ext, ".txt", "{text}");
            assert_eq!(d.render, PreviewRender::Text);
            assert!(!d.is_denylisted);

            let mut with_bom = UTF8_BOM.to_vec();
            with_bom.extend_from_slice(text.as_bytes());
            assert_eq!(detect_file_type(&with_bom).ext, ".txt", "{text}");

            let mut utf16 = vec![0xff, 0xfe];
            utf16.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
            assert_eq!(detect_file_type(&utf16).ext, ".txt", "{text}");
        }
    }

    /// The head ends at a fixed byte, which for a long text is usually inside a
    /// character.
    #[test]
    fn a_character_cut_by_the_end_of_the_head_does_not_hide_the_text() {
        for shift in 0..3 {
            let text = format!("{}{}", "a".repeat(shift), "文".repeat(DETECT_HEAD_BYTES));
            assert_eq!(detect_file_type(text.as_bytes()).ext, ".txt", "{shift}");
        }
    }

    #[test]
    fn an_old_encoding_of_a_mostly_ascii_text_is_still_text() {
        let latin1 = b"The word caf\xe9 has one letter that is not ASCII here.";
        assert_eq!(detect_file_type(latin1).ext, ".txt");
    }

    #[test]
    fn valid_utf8_full_of_control_characters_is_not_text() {
        for bytes in [&[0x01, 0x02, 0x00, 0x41][..], &[0xff, 0xfe, 0x01, 0x00]] {
            assert!(detect_file_type(bytes).is_denylisted, "{bytes:?}");
        }
    }

    #[test]
    fn plain_text_falls_to_txt() {
        let d = detect_file_type(b"just some words and a sentence.\n");
        assert_eq!(d.ext, ".txt");
        assert_eq!(d.render, PreviewRender::Text);
        assert_eq!(d.label, FileLabel::Text);
    }

    #[test]
    fn mp4_ftyp_is_video() {
        let mut b = vec![0x00, 0x00, 0x00, 0x18];
        b.extend_from_slice(b"ftypmp42");
        b.extend_from_slice(&[0u8; 8]);
        let d = detect_file_type(&b);
        assert_eq!(d.ext, ".mp4");
        assert_eq!(d.render, PreviewRender::Video);
        assert!(render_matches_ext(&d));
    }

    #[test]
    fn heic_is_image_but_not_renderable() {
        let mut b = vec![0x00, 0x00, 0x00, 0x18];
        b.extend_from_slice(b"ftypheic");
        b.extend_from_slice(&[0u8; 8]);
        let d = detect_file_type(&b);
        assert_eq!(d.ext, ".heic");
        assert_eq!(d.label, FileLabel::Image);
        // Known image format with no browser renderer: download-only.
        assert_eq!(d.render, PreviewRender::None);
        assert!(!d.is_denylisted);
    }

    #[test]
    fn docx_zip_subtype_is_document_no_render() {
        let mut b = vec![0x50, 0x4b, 0x03, 0x04];
        b.extend_from_slice(&[0u8; 26]);
        b.extend_from_slice(b"word/document.xml");
        b.resize(600, 0);
        let d = detect_file_type(&b);
        assert_eq!(d.ext, ".docx");
        assert_eq!(d.label, FileLabel::Document);
        assert_eq!(d.render, PreviewRender::None);
        assert!(!d.is_denylisted);
    }

    /// The security-load-bearing rows: every executable shape collapses to a
    /// denylisted `.bin`, never an executable extension.
    #[test]
    fn executables_are_denylisted_bin() {
        let shapes: &[&[u8]] = &[
            b"MZ\x90\x00",             // PE
            &[0x7f, 0x45, 0x4c, 0x46], // ELF
            &[0xcf, 0xfa, 0xed, 0xfe], // Mach-O 64 LE
            &[0xce, 0xfa, 0xed, 0xfe], // Mach-O 32 LE
            &[0xfe, 0xed, 0xfa, 0xce], // Mach-O BE
            &[0xfe, 0xed, 0xfa, 0xcf], // Mach-O 64 BE
            &[0xca, 0xfe, 0xba, 0xbe], // fat / Java class
        ];
        for shape in shapes {
            let d = detect_file_type(shape);
            assert_eq!(d.ext, ".bin", "executable must be .bin: {shape:02x?}");
            assert!(
                d.is_denylisted,
                "executable must be denylisted: {shape:02x?}"
            );
            assert_eq!(d.render, PreviewRender::None);
            assert_eq!(d.label, FileLabel::Executable);
        }
    }

    #[test]
    fn unknown_bytes_are_denylisted_bin() {
        // High-entropy bytes that match no signature and are not text.
        let d = detect_file_type(&[0xde, 0xad, 0xbe, 0xef, 0x01, 0x99, 0xfc, 0x00]);
        assert_eq!(d.ext, ".bin");
        assert!(d.is_denylisted);
        assert_eq!(d.label, FileLabel::Unknown);
    }

    #[test]
    fn empty_input_is_unknown_denylisted() {
        let d = detect_file_type(&[]);
        assert_eq!(d.ext, ".bin");
        assert!(d.is_denylisted);
    }

    /// Detection reads only the first 4 KiB — a huge buffer with a PNG header
    /// detects without scanning the tail.
    #[test]
    fn only_the_head_is_read() {
        let mut b = vec![0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a];
        b.resize(10 * 1024 * 1024, 0xff);
        assert_eq!(detect_file_type(&b).ext, ".png");
    }
}
