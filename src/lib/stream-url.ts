// Build the webview-loadable URL for a `stream://` preview handle.
//
// The recipient open path never returns plaintext bytes; it returns an opaque
// 256-bit token, and the verified plaintext reaches the webview only through the
// `stream://` custom protocol. An `<img>`, a sandboxed `<iframe>`, a media
// element, or PDF.js is pointed at the URL this helper produces; the Rust
// protocol handler matches the token from the final path segment and serves the
// bytes (honouring HTTP range requests, with a strict per-type Content-Type and,
// for documents, a strict response CSP).
//
// Tauri's `convertFileSrc(token, 'stream')` is the single source of the
// platform-correct URL form: `stream://localhost/<token>` on macOS/Linux and the
// `http://stream.localhost/<token>` form on Windows (where a custom scheme is
// served through the embedded http handler). Both forms land in the same Rust
// parser, which takes the last path segment as the token. We never hand-format
// the URL — the platform host normalization is the toolkit's job.

import { convertFileSrc } from '@tauri-apps/api/core';

// The custom protocol scheme the Rust core registers for verified-plaintext
// preview. Must match the `register_asynchronous_uri_scheme_protocol` name.
const STREAM_PROTOCOL = 'stream';

/**
 * Convert a preview `stream://` token into the platform-correct URL a webview
 * element can load. The token is a 256-bit lowercase-hex capability minted by
 * the open path; it is passed verbatim as the single path segment the handler
 * parses back out.
 */
export function streamUrl(token: string): string {
  return convertFileSrc(token, STREAM_PROTOCOL);
}
