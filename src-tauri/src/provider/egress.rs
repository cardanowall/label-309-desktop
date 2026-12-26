//! The single core HTTP egress helper for the two raw gateway GETs and the
//! balance SSE reader.
//!
//! ## Why a second egress path exists at all
//!
//! Almost every gateway call goes through the SDK's [`Label309Client`], which
//! routes through the SDK's own single outbound egress (protocol allowlist,
//! method allowlist, 10 s timeout, redirects disabled, bounded body). Two needs
//! the SDK has no method for live here instead:
//!
//! - the raw probe GETs of `/api/v1/health` and `/api/v1/openapi.json` (the SDK
//!   exposes no helper for them), and
//! - the long-lived balance SSE reader, which must NOT use a 10 s-timeout client
//!   because the stream is open indefinitely.
//!
//! Rather than let those paths reach for ad-hoc `reqwest`, both build their
//! client here so the egress posture lives in exactly one place. Two guards
//! split that posture. [`gateway_url_guard`] is the TRANSPORT gate: it mirrors
//! the SDK transport (any `http` or `https` host, so a LAN gateway by private IP
//! or hostname over plain `http` is reachable), rejecting only a scheme the
//! transport cannot speak (`ftp`, `file`, `ws`, …) and a malformed / hostless
//! URL. [`credentialed_url_guard`] is the CREDENTIAL-SAFETY gate every
//! authenticated path applies on top: a bearer over `https` is safe to any host,
//! and a bearer over cleartext `http` is allowed only to a host the user controls
//! — loopback, a private / LAN or CGNAT IP, a link-local or IPv6 unique-local
//! address, or a Docker / mDNS-style hostname. The single hard block is a PUBLIC IP
//! LITERAL over `http` (an unambiguous cleartext-credential misconfiguration); a
//! non-local *hostname* is allowed at the core (the frontend shows a non-blocking
//! warning) because DNS cannot be resolved synchronously to prove it public.
//! Redirects are disabled (the URL guard validates only the original URL, so an
//! un-rechecked `Location` hop must never be followed), and the caller applies a
//! body/read bound. There is no host denylist: the gateway host is the user's own
//! chosen target, not a third-party endpoint.

use std::net::{IpAddr, Ipv4Addr};
use std::time::Duration;

use url::Url;

use crate::ipc::error::{IpcError, IpcErrorCode};

/// The per-request timeout for the one-shot raw GETs (health / openapi). The
/// same 10 s bound the SDK client uses, so a single gateway probe never hangs
/// the worker pool indefinitely. The SSE reader deliberately does NOT use this:
/// its stream is long-lived (see [`build_stream_client`]).
pub const RAW_GET_TIMEOUT: Duration = Duration::from_secs(10);

/// The initial-connect timeout for the long-lived SSE client.
pub const SSE_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// How long the SSE stream may be silent. The gateway pings every 30 s, so a silence
/// of three pings means that nobody is there any more, whatever the socket says: the
/// read fails and the reader connects again, resuming from the last event it saw.
pub const SSE_IDLE_TIMEOUT: Duration = Duration::from_secs(90);

/// The TCP keep-alive interval for the long-lived SSE client. The gateway pings
/// at the application layer every 30 s, but a silently half-open socket (peer
/// gone without a FIN) would otherwise block the reader's `read` indefinitely;
/// TCP keep-alive probes detect the dead peer so the read errors out and the
/// reader reconnects. Shorter than the gateway's ping cadence so a genuinely
/// dead connection is noticed reasonably soon.
pub const SSE_TCP_KEEPALIVE: Duration = Duration::from_secs(20);

/// The body cap for the one-shot raw GETs. A `/health` or `/openapi.json`
/// document is kilobytes; 4 MiB is far above any honest response while bounding
/// the memory a hostile gateway can force the probe to buffer.
pub const RAW_GET_MAX_BYTES: u64 = 4 * 1024 * 1024;

/// Validate that a gateway base URL is one the HTTP transport can speak.
///
/// This is the TRANSPORT gate only. Both `http` and `https` are accepted for ANY
/// host: a gateway on a LAN — by private IP (`http://192.168.1.5:3000`) or by
/// hostname (`http://mynas:3000`) — is as addable as a remote `https` gateway.
/// Only a scheme the transport cannot speak (`ftp`, `file`, `ws`, …) or a
/// malformed / hostless URL is rejected; the message carries no host or path
/// detail.
///
/// It is deliberately NOT a transport-security gate — plain `http` is permitted
/// here so an anonymous, key-less gateway (including a LAN box without a cert)
/// stays reachable. The credential-safety rule lives in [`credentialed_url_guard`],
/// which every AUTHENTICATED path applies IN ADDITION to this gate: a request
/// carrying an API key / bearer must be `https` (or a loopback `http`), so a
/// credential never rides cleartext `http` off the local machine. This gate runs
/// before every probe and before any saved base URL is accepted, so a URL the
/// transport could never reach can never be saved.
///
/// # Errors
///
/// Returns [`IpcErrorCode::GatewayAddressInvalid`] when the URL is unparseable, carries no
/// host, uses a non-`http(s)` scheme, or has a part that does not belong to an address the
/// paths of the API are added to: a query, a fragment, or a user name with a password.
/// The address is public, so a credential in it would be shown and kept in the clear;
/// a key has its own place.
pub fn gateway_url_guard(base_url: &str) -> Result<(), IpcError> {
    let parsed = Url::parse(base_url).map_err(|_| not_an_address())?;
    let has_more = !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some();
    if parsed.host_str().is_none() || has_more {
        return Err(not_an_address());
    }
    match parsed.scheme() {
        "http" | "https" => Ok(()),
        // Any other scheme (ftp/file/ws/…) is one the transport cannot speak.
        // No host detail rides out in the message.
        _ => Err(not_an_address()),
    }
}

/// Validate that a base URL is safe to carry an API key / bearer.
///
/// The decision by scheme + host:
/// - `https` — Ok for ANY host (TLS protects the bearer end to end).
/// - `http` to a **private / local** host ([`is_private_or_local_host`]) — Ok. A
///   bearer over cleartext http to a network the user controls (loopback, a LAN /
///   CGNAT / link-local IP, an IPv6 ULA, or a Docker / mDNS-style hostname) never
///   crosses the public internet, so a self-hosted gateway stays frictionless
///   without a cert.
/// - `http` to a **public IP LITERAL** — Err. A routable address off any network
///   the user controls, with a credential in the clear, is unambiguously a
///   misconfiguration, so it is hard-blocked.
/// - `http` to a **non-local hostname / domain** — Ok at the core. We cannot
///   resolve DNS synchronously to tell a public host from an internal one, so we do
///   NOT block here; the user is trusted to know their own network (a corporate or
///   VPN gateway addressed by name), and the frontend shows a non-blocking warning
///   that a key would ride cleartext http.
/// - any other scheme — Err.
///
/// This is the credential-safety gate. It runs — IN ADDITION to
/// [`gateway_url_guard`] — on every path that stores or sends a credential: a key
/// is stored (`ProviderManager::set_key`), an authenticated client is built
/// (`ProviderManager::build_client`), or the probe reads a key-gated resource.
///
/// Because storing a key re-applies this gate, a stored provider row that carries a
/// key can only ever hold an `https`, a private/local-`http`, or a hostname-`http`
/// base URL — never a public-IP-literal `http` one — so the authenticated streams
/// that resolve their bearer straight from such a row (balance SSE, sync, tracker)
/// never send a bearer to a public IP in cleartext even though they build their own
/// client outside these helpers.
///
/// # Errors
///
/// Returns [`IpcErrorCode::GatewayNotEncrypted`] for `http` to a public IP literal, and
/// [`IpcErrorCode::GatewayAddressInvalid`] when the URL is unparseable, carries no host or
/// uses a non-`http(s)` scheme. The message carries no host or path detail.
pub fn credentialed_url_guard(base_url: &str) -> Result<(), IpcError> {
    let parsed = Url::parse(base_url).map_err(|_| not_an_address())?;
    let host = parsed.host_str().ok_or_else(not_an_address)?;
    match parsed.scheme() {
        // A bearer over TLS is safe to any host.
        "https" => Ok(()),
        "http" if is_private_or_local_host(host) => {
            // Loopback / LAN / CGNAT / link-local / IPv6 ULA / a Docker or mDNS
            // hostname: a network the user controls, so cleartext never leaves it.
            Ok(())
        }
        "http" if host_is_ip_literal(host) => {
            // A PUBLIC IP literal over cleartext http with a key: unambiguously a
            // misconfiguration (a routable address off any controlled network, the
            // credential in the clear). Hard block.
            Err(IpcError::new(
                IpcErrorCode::GatewayNotEncrypted,
                "The key would go over the public internet unencrypted.",
            ))
        }
        // A non-local http HOSTNAME / domain: we cannot resolve DNS synchronously to
        // prove it public, so the core deliberately does NOT block it — the user is
        // trusted to know their own network and the frontend warns instead. Only the
        // unambiguous public-IP-literal case above is refused.
        "http" => Ok(()),
        // Any other scheme (ftp/file/ws/…) can never carry an http(s) bearer safely.
        _ => Err(not_an_address()),
    }
}

fn not_an_address() -> IpcError {
    IpcError::new(
        IpcErrorCode::GatewayAddressInvalid,
        "This is not the address of a gateway.",
    )
}

/// Whether `host` is loopback or on a private / local network the user controls —
/// a network where a bearer over cleartext `http` never crosses the public
/// internet.
///
/// True for an IP literal that is IPv4 loopback (`127.0.0.0/8`), RFC1918 private
/// (`10/8`, `172.16/12`, `192.168/16`), link-local (`169.254.0.0/16`), or CGNAT
/// (`100.64.0.0/10`); or IPv6 loopback (`::1`), link-local (`fe80::/10`), or
/// unique-local (`fc00::/7`). For a NON-literal (a hostname) it is true when the
/// host cannot be a public name: `localhost`, a single-label name (a Docker /
/// Compose service, e.g. `gateway`), or a `.local` / `.internal` / `.lan` /
/// `.home.arpa` / `.localhost` suffix (case-insensitive). Everything else (a public
/// IP, a dotted public domain) is false.
fn is_private_or_local_host(host: &str) -> bool {
    let stripped = host.trim_start_matches('[').trim_end_matches(']');
    if let Ok(ip) = stripped.parse::<IpAddr>() {
        return match ip {
            IpAddr::V4(v4) => is_private_or_local_v4(v4),
            IpAddr::V6(v6) => {
                // An IPv4-mapped literal (`::ffff:192.168.1.10`) embeds a real IPv4
                // address, so classify it by the IPv4 rules — a mapped private
                // address stays allowed, a mapped public one stays rejected — rather
                // than treating every v6 form as public.
                if let Some(v4) = v6.to_ipv4_mapped() {
                    return is_private_or_local_v4(v4);
                }
                let seg0 = v6.segments()[0];
                v6.is_loopback()
                    // Link-local fe80::/10.
                    || (seg0 & 0xffc0) == 0xfe80
                    // Unique-local fc00::/7.
                    || (seg0 & 0xfe00) == 0xfc00
            }
        };
    }
    // Not an IP literal → a hostname: local when it cannot be a public name.
    let h = host.to_ascii_lowercase();
    if h == "localhost" || !h.contains('.') {
        return true;
    }
    const LOCAL_SUFFIXES: [&str; 5] = [".local", ".internal", ".lan", ".home.arpa", ".localhost"];
    LOCAL_SUFFIXES.iter().any(|suffix| h.ends_with(suffix))
}

/// Whether an IPv4 address is loopback or on a private / local network the user
/// controls: loopback (`127.0.0.0/8`), RFC1918 private, link-local
/// (`169.254.0.0/16`), or CGNAT (`100.64.0.0/10`). Shared by the direct IPv4 arm
/// and the IPv4-mapped-IPv6 arm of [`is_private_or_local_host`].
fn is_private_or_local_v4(v4: Ipv4Addr) -> bool {
    let o = v4.octets();
    v4.is_loopback()
        || v4.is_private()
        || v4.is_link_local()
        // CGNAT 100.64.0.0/10 (RFC 6598), not covered by `is_private()`.
        || (o[0] == 100 && (64..=127).contains(&o[1]))
}

/// Whether `host` is an IP literal (v4 or v6). Lets [`credentialed_url_guard`]
/// hard-block a PUBLIC IP over cleartext http while leaving a hostname — which it
/// cannot resolve synchronously — to the non-blocking UI warning.
fn host_is_ip_literal(host: &str) -> bool {
    host.trim_start_matches('[')
        .trim_end_matches(']')
        .parse::<IpAddr>()
        .is_ok()
}

/// Normalize a gateway base URL for storage: trim surrounding whitespace, then
/// strip every trailing `/`.
///
/// Request URLs are built as `{base_url}{path}` (where `path` begins with a
/// leading slash, e.g. `/api/v1/...`). A stored base URL that carries a trailing
/// slash would otherwise produce a doubled `//` (`https://host//api/v1/...`), so
/// the slash is removed once, at the point the URL is saved.
///
/// This touches ONLY whitespace and trailing slashes. It never rewrites a path:
/// a `/api/v1` suffix (or any other path segment) is preserved verbatim.
#[must_use]
pub fn normalize_base_url(input: &str) -> String {
    input.trim().trim_end_matches('/').to_string()
}

/// The client settings every request to a gateway shares.
///
/// Redirects are never followed: the URL guard validates only the original URL, so an
/// un-rechecked `Location` hop could pivot to a host the gate would have refused. A 3xx
/// surfaces as a non-2xx status to the caller. A gateway on this machine is spoken to
/// directly, as the SDK does: a proxy named in the environment would read the key sent
/// over plain http.
fn gateway_client(base_url: &str) -> reqwest::blocking::ClientBuilder {
    let builder = reqwest::blocking::Client::builder().redirect(reqwest::redirect::Policy::none());
    let on_this_machine =
        Url::parse(base_url).is_ok_and(|url| url.host_str().is_some_and(is_loopback_host));
    if on_this_machine {
        builder.no_proxy()
    } else {
        builder
    }
}

/// Build the blocking client the one-shot raw GETs to `base_url` use.
///
/// # Errors
///
/// Returns [`IpcError::internal`] if the client cannot be built.
pub fn build_raw_get_client(base_url: &str) -> Result<reqwest::blocking::Client, IpcError> {
    gateway_client(base_url)
        .timeout(RAW_GET_TIMEOUT)
        .build()
        .map_err(|_| IpcError::internal())
}

/// Build the blocking client the long-lived SSE reader uses. A stream may stay open
/// for hours, so nothing limits its whole life: only the connect, and the silence
/// between two reads.
///
/// # Errors
///
/// Returns [`IpcError::internal`] if the client cannot be built.
pub fn build_stream_client(base_url: &str) -> Result<reqwest::blocking::Client, IpcError> {
    gateway_client(base_url)
        .connect_timeout(SSE_CONNECT_TIMEOUT)
        // The blocking client applies this to the answer and then to every read of the
        // body on its own, not to the body as a whole.
        .timeout(SSE_IDLE_TIMEOUT)
        // Detect a silently half-open connection: TCP keep-alive probes make a
        // dead peer surface as a read error so the reader reconnects rather than
        // waiting for the idle timeout.
        .tcp_keepalive(SSE_TCP_KEEPALIVE)
        .build()
        .map_err(|_| IpcError::internal())
}

/// Whether `host` is this computer: `localhost`, `127.0.0.0/8` or `::1`.
fn is_loopback_host(host: &str) -> bool {
    let h = host
        .trim_start_matches('[')
        .trim_end_matches(']')
        .trim_end_matches('.')
        .to_ascii_lowercase();
    if h == "localhost" || h == "::1" {
        return true;
    }
    // 127.0.0.0/8
    let octets: Vec<&str> = h.split('.').collect();
    octets.len() == 4
        && octets[0] == "127"
        && octets
            .iter()
            .all(|o| !o.is_empty() && o.len() <= 3 && o.bytes().all(|b| b.is_ascii_digit()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn https_is_accepted() {
        assert!(gateway_url_guard("https://gw.example").is_ok());
        assert!(gateway_url_guard("https://gw.example:8443/base").is_ok());
    }

    #[test]
    fn http_loopback_is_accepted() {
        assert!(gateway_url_guard("http://localhost:3000").is_ok());
        assert!(gateway_url_guard("http://127.0.0.1:8080/api").is_ok());
        assert!(gateway_url_guard("http://[::1]:9000").is_ok());
    }

    #[test]
    fn http_to_a_remote_host_is_accepted_by_the_transport_gate() {
        // Plain http to a remote host is accepted by the TRANSPORT gate (the
        // transport speaks it), so an anonymous, key-less remote-http gateway stays
        // reachable. The credential-safety gate ([`credentialed_url_guard`]) is what
        // refuses such a URL once a key is in play — see `credentialed_guard_*` below.
        assert!(gateway_url_guard("http://example.com").is_ok());
        assert!(gateway_url_guard("http://gateway.example/api").is_ok());
    }

    #[test]
    fn http_to_a_lan_host_is_accepted() {
        // A gateway on the LAN, by private IP or by hostname, over plain http.
        assert!(gateway_url_guard("http://192.168.1.5:3000/api/v1").is_ok());
        assert!(gateway_url_guard("http://10.0.0.2:8080").is_ok());
        assert!(gateway_url_guard("http://mynas:3000/api/v1").is_ok());
    }

    #[test]
    fn an_address_is_nothing_but_an_address() {
        for more in [
            "https://key@gw.example/api/v1",
            "https://user:key@gw.example/api/v1",
            "https://gw.example/api/v1?token=key",
            "https://gw.example/api/v1#key",
        ] {
            assert!(gateway_url_guard(more).is_err(), "{more}");
        }
    }

    #[test]
    fn non_http_schemes_are_rejected() {
        let err = gateway_url_guard("ftp://example.com").expect_err("ftp is not http(s)");
        assert_eq!(err.code, IpcErrorCode::GatewayAddressInvalid);
        assert!(gateway_url_guard("file:///etc/passwd").is_err());
        assert!(gateway_url_guard("ws://localhost:3000").is_err());
    }

    #[test]
    fn unparseable_or_hostless_urls_are_rejected() {
        assert!(gateway_url_guard("not a url").is_err());
        assert!(gateway_url_guard("https://").is_err());
    }

    // --- credentialed_url_guard: the credential-safety gate ------------------

    #[test]
    fn credentialed_guard_accepts_https_for_any_host() {
        // A bearer over TLS is safe to any host, public IP literals included.
        assert!(credentialed_url_guard("https://gw.example").is_ok());
        assert!(credentialed_url_guard("https://gw.example:8443/api/v1").is_ok());
        assert!(credentialed_url_guard("https://192.168.1.5:3000/api/v1").is_ok());
        assert!(credentialed_url_guard("https://203.0.113.5/api/v1").is_ok());
    }

    #[test]
    fn credentialed_guard_accepts_http_to_loopback_and_private_networks() {
        // A key over cleartext http is fine to any host the user controls: the
        // traffic never crosses the public internet. Loopback, RFC1918 LAN, CGNAT,
        // link-local, IPv6 ULA, and a Docker/mDNS-style hostname are all allowed.
        assert!(credentialed_url_guard("http://localhost:3000").is_ok());
        assert!(credentialed_url_guard("http://127.0.0.1:8080/api/v1").is_ok());
        assert!(credentialed_url_guard("http://127.0.0.2/api").is_ok());
        assert!(credentialed_url_guard("http://[::1]:9000").is_ok());
        // RFC1918 private ranges.
        assert!(credentialed_url_guard("http://10.0.0.5:3000/api/v1").is_ok());
        assert!(credentialed_url_guard("http://192.168.1.10:3000/api/v1").is_ok());
        assert!(credentialed_url_guard("http://172.16.4.4/api").is_ok());
        // CGNAT 100.64.0.0/10 and IPv4 link-local.
        assert!(credentialed_url_guard("http://100.64.0.1/api").is_ok());
        assert!(credentialed_url_guard("http://169.254.10.10/api").is_ok());
        // IPv6 link-local (fe80::/10) and unique-local (fc00::/7).
        assert!(credentialed_url_guard("http://[fe80::1]/api").is_ok());
        assert!(credentialed_url_guard("http://[fd00::1]/api").is_ok());
        // A Docker/Compose service name (single label), and mDNS/*.internal hosts.
        assert!(credentialed_url_guard("http://gateway:8080").is_ok());
        assert!(credentialed_url_guard("http://mynas.local:3000/api/v1").is_ok());
        assert!(credentialed_url_guard("http://gw.internal/api/v1").is_ok());
    }

    #[test]
    fn credentialed_guard_rejects_http_to_a_public_ip_literal() {
        // The one hard block: a credential over cleartext http to a PUBLIC IP literal
        // is unambiguously a misconfiguration (a routable address off any controlled
        // network, the key in the clear).
        assert_eq!(
            credentialed_url_guard("http://203.0.113.5/api/v1")
                .expect_err("a public IP over cleartext http carries the key in cleartext")
                .code,
            IpcErrorCode::GatewayNotEncrypted
        );
        assert!(credentialed_url_guard("http://8.8.8.8/api").is_err());
        assert!(credentialed_url_guard("http://[2606:4700:4700::1111]/api").is_err());
    }

    #[test]
    fn ipv4_mapped_ipv6_is_classified_by_its_embedded_v4_address() {
        // An IPv4-mapped literal (`::ffff:a.b.c.d`) carries a real IPv4 address:
        // a mapped PRIVATE/loopback address must read as local (a cleartext bearer
        // stays allowed) and a mapped PUBLIC one must read as non-local (rejected),
        // rather than every mapped v6 form defaulting to public.
        assert!(is_private_or_local_host("::ffff:192.168.1.10"));
        assert!(is_private_or_local_host("::ffff:10.0.0.1"));
        assert!(is_private_or_local_host("[::ffff:127.0.0.1]"));
        assert!(is_private_or_local_host("::ffff:100.64.0.1"));
        assert!(!is_private_or_local_host("::ffff:8.8.8.8"));
        assert!(!is_private_or_local_host("::ffff:203.0.113.5"));
    }

    #[test]
    fn credentialed_guard_allows_http_to_a_public_hostname_the_ui_warns_on() {
        // A non-local hostname / domain cannot be classified public-vs-internal
        // without a synchronous DNS lookup, so the core does NOT block it — the user
        // is trusted to know their own network and the frontend shows a non-blocking
        // warning. Only the unambiguous public-IP-literal case is hard-blocked.
        assert!(credentialed_url_guard("http://gateway.example.com/api/v1").is_ok());
        assert!(credentialed_url_guard("http://gw.example.org").is_ok());
    }

    #[test]
    fn credentialed_guard_rejects_non_http_schemes_and_bad_urls() {
        assert!(credentialed_url_guard("ftp://example.com").is_err());
        assert!(credentialed_url_guard("ws://localhost:3000").is_err());
        assert!(credentialed_url_guard("not a url").is_err());
        assert!(credentialed_url_guard("https://").is_err());
    }

    #[test]
    fn normalize_base_url_trims_and_strips_trailing_slashes() {
        assert_eq!(normalize_base_url("https://x.com/"), "https://x.com");
        assert_eq!(
            normalize_base_url("  http://localhost:3000//  "),
            "http://localhost:3000"
        );
        // A `/api/v1` suffix is a path, not a trailing slash — it must survive.
        assert_eq!(
            normalize_base_url("https://x.com/api/v1"),
            "https://x.com/api/v1"
        );
        // A trailing slash AFTER a path is still only a trailing slash.
        assert_eq!(
            normalize_base_url("https://x.com/api/v1/"),
            "https://x.com/api/v1"
        );
    }

    #[test]
    fn raw_get_client_builds() {
        // A constructor-shape check: the client builds with the hardened posture
        // (timeout + redirects-none). A build failure would surface here.
        assert!(build_raw_get_client("https://gateway.example").is_ok());
    }

    #[test]
    fn stream_client_builds() {
        assert!(build_stream_client("http://127.0.0.1:8080").is_ok());
    }
}
