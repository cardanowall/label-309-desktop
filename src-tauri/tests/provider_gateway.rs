//! Integration tests over the provider gateway client, the SAFE conformance
//! probe, and the balance SSE reader, driven against a hand-rolled localhost stub
//! gateway.
//!
//! The stub serves ONLY safe `GET` endpoints with canned responses — it has no
//! quote / publish / upload handler — so no test here can spend or publish. The
//! probe itself only issues GETs, so even against a real gateway it cannot spend.
//! `http://127.0.0.1:<port>` passes the gateway-URL egress gate (any http(s) host
//! does), so the production client and probe run unmodified against the stub.
//!
//! The configured base carries the gateway's version segment, exactly as a real
//! deployment does: the stub's base is `http://127.0.0.1:<port>/api/v1`, and the
//! client/probe append the bare resource suffixes (`/health`, `/records`, …),
//! which resolve to the `/api/v1/*` routes the stub serves.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use zeroize::Zeroizing;

use cardanowall::client::Label309Client;
use cardanowall_desktop_lib::provider::balance_stream::{self, BalanceSink};
use cardanowall_desktop_lib::provider::client::build_client;
use cardanowall_desktop_lib::provider::dto::ProbeVerdict;
use cardanowall_desktop_lib::provider::probe::{self, HttpProbeFetcher, KeyedClient};

// ---------------------------------------------------------------------------
// Stub gateway
// ---------------------------------------------------------------------------

/// A canned reply for one route: an explicit HTTP status plus a body. The
/// content type is JSON unless the body is the non-JSON garbage sentinel.
#[derive(Clone)]
struct Reply {
    status: u16,
    body: String,
    json: bool,
}

impl Reply {
    fn ok_json(body: &str) -> Self {
        Self {
            status: 200,
            body: body.to_string(),
            json: true,
        }
    }
    fn status_json(status: u16, body: &str) -> Self {
        Self {
            status,
            body: body.to_string(),
            json: true,
        }
    }
    fn ok_garbage() -> Self {
        Self {
            status: 200,
            body: "this is not json at all".to_string(),
            json: false,
        }
    }
}

/// A configurable canned-response gateway over a localhost TCP listener. Each
/// field is the full reply (status + body) for one safe GET route.
#[derive(Clone)]
struct StubConfig {
    /// `GET /api/v1/health`.
    health: Reply,
    /// `GET /api/v1/openapi.json`.
    openapi: Reply,
    /// `GET /api/v1/records` (the list envelope).
    records: Reply,
    /// `GET /api/v1/account/balance`.
    balance: Reply,
}

impl StubConfig {
    /// A fully conforming gateway.
    fn conforming() -> Self {
        Self {
            health: Reply::ok_json(
                r#"{"status":"ok","version":"0.1.0","cardano_tip_height":123,"cardano_tip_age_seconds":5,"db_ok":true}"#,
            ),
            openapi: Reply::ok_json(&full_openapi()),
            records: Reply::ok_json(
                r#"{"object":"list","data":[],"has_more":false,"next_cursor":null,"url":"/api/v1/records"}"#,
            ),
            balance: Reply::ok_json(r#"{"balance_usd_micros":"1250000"}"#),
        }
    }
}

/// A running stub gateway. Dropping it stops the accept loop.
struct StubGateway {
    base_url: String,
    stop: Arc<AtomicBool>,
}

impl Drop for StubGateway {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

/// Start the stub on an ephemeral localhost port, serving the configured safe
/// GETs. Returns the gateway handle; its `base_url` carries the version segment
/// (`http://127.0.0.1:<port>/api/v1`), so the client/probe's bare suffixes resolve
/// to the `/api/v1/*` routes the stub serves.
fn start_stub(config: StubConfig) -> StubGateway {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind stub gateway");
    let addr = listener.local_addr().unwrap();
    listener
        .set_nonblocking(true)
        .expect("nonblocking listener");
    let stop = Arc::new(AtomicBool::new(false));
    let stop_for_thread = Arc::clone(&stop);

    std::thread::spawn(move || {
        for stream in listener.incoming() {
            if stop_for_thread.load(Ordering::SeqCst) {
                break;
            }
            match stream {
                Ok(stream) => {
                    // On macOS and the BSDs the connection inherits the listener's
                    // mode, and a read before the request arrived would fail.
                    stream.set_nonblocking(false).expect("blocking connection");
                    let cfg = config.clone();
                    std::thread::spawn(move || handle_connection(stream, &cfg));
                }
                Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(_) => break,
            }
        }
    });

    StubGateway {
        base_url: format!("http://{addr}/api/v1"),
        stop,
    }
}

/// Serve one connection: read the request line, route on the path, write a canned
/// response. Only safe GETs are handled; anything else is a 404.
fn handle_connection(mut stream: TcpStream, config: &StubConfig) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut request_line = String::new();
    if reader.read_line(&mut request_line).is_err() {
        return;
    }
    // Drain headers (we do not need them, but must consume to keep the socket sane).
    let mut header = String::new();
    loop {
        header.clear();
        if reader.read_line(&mut header).unwrap_or(0) == 0 {
            break;
        }
        if header == "\r\n" || header == "\n" {
            break;
        }
    }

    let path = request_line.split_whitespace().nth(1).unwrap_or("");
    // Only GETs are served — the stub has NO spend/publish/upload route at all.
    let response = route(path, config);
    let _ = stream.write_all(response.as_bytes());
    let _ = stream.flush();
}

/// Map a request path to a full HTTP/1.1 response string.
fn route(path: &str, config: &StubConfig) -> String {
    let reply = match path {
        "/api/v1/health" => &config.health,
        "/api/v1/openapi.json" => &config.openapi,
        // The records list (limit param ignored by the stub).
        p if p.starts_with("/api/v1/records") => &config.records,
        "/api/v1/account/balance" => &config.balance,
        _ => return render(404, r#"{"code":"not-found"}"#, true),
    };
    render(reply.status, &reply.body, reply.json)
}

/// Render a full HTTP/1.1 response with the given status, body, and content type.
fn render(status: u16, body: &str, json: bool) -> String {
    let reason = match status {
        200 => "OK",
        403 => "Forbidden",
        404 => "Not Found",
        500 => "Internal Server Error",
        503 => "Service Unavailable",
        _ => "Status",
    };
    let content_type = if json {
        "application/json"
    } else {
        "text/plain"
    };
    format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body.len(),
        body
    )
}

/// The full reference path set, so the conforming stub's badge lights up every
/// capability. The gateway declares its OpenAPI paths as bare resource suffixes
/// (the version segment is the spec's `servers` base, not a path prefix), so the
/// keys here are bare — exactly what the probe's capability detection matches.
fn full_openapi() -> String {
    r#"{
      "openapi":"3.1.0",
      "info":{"title":"Label 309 Gateway API","version":"0.3.0"},
      "paths":{
        "/poe/uploads":{},
        "/poe/uploads/sessions":{},
        "/poe/publish-batch":{},
        "/poe/events/{poe_id}":{},
        "/account/balance/events":{},
        "/records/count":{},
        "/webhooks":{}
      }
    }"#
    .to_string()
}

/// Build the production probe fetcher against a stub. `has_key` chooses whether
/// the client carries a bearer key (and whether the balance check runs).
fn fetcher_for<'a>(
    base_url: &'a str,
    client: &'a Label309Client,
    has_key: bool,
) -> HttpProbeFetcher<'a> {
    let keyed = has_key.then_some(KeyedClient {
        client,
        is_allowed: &|| true,
    });
    HttpProbeFetcher::new(base_url, client, keyed)
}

fn verdict_of(
    report: &cardanowall_desktop_lib::provider::dto::ProbeReport,
    id: &str,
) -> ProbeVerdict {
    report
        .checks
        .iter()
        .find(|c| c.id == id)
        .unwrap_or_else(|| panic!("check {id} present"))
        .verdict
}

// ---------------------------------------------------------------------------
// T3 — conforming gateway → pass badge
// ---------------------------------------------------------------------------

#[test]
fn t3_conforming_gateway_passes_with_full_capabilities() {
    let stub = start_stub(StubConfig::conforming());
    let client = build_client(&stub.base_url, Some("test-key".to_string())).unwrap();
    let fetcher = fetcher_for(&stub.base_url, &client, true);
    let (report, health) = probe::run_probe(&fetcher, &stub.base_url, true, 1000);

    assert!(report.conforming, "a conforming gateway must be trusted");
    assert_eq!(report.badge.overall, ProbeVerdict::Pass);
    assert_eq!(verdict_of(&report, "health"), ProbeVerdict::Pass);
    assert_eq!(verdict_of(&report, "openapi"), ProbeVerdict::Pass);
    assert_eq!(verdict_of(&report, "records-read"), ProbeVerdict::Pass);
    assert_eq!(verdict_of(&report, "balance-auth"), ProbeVerdict::Pass);

    // Every declared capability is detected from the served openapi paths.
    assert!(report.badge.storage);
    assert!(report.badge.resumable_upload);
    assert!(report.badge.batch_publish);
    assert!(report.badge.record_sse);
    assert!(report.badge.balance_sse);
    assert!(report.badge.record_count);
    assert!(report.badge.webhooks);
    assert!(report.badge.looks_like_label309);
    assert_eq!(report.badge.engine_version.as_deref(), Some("0.1.0"));
    assert_eq!(report.badge.contract_version.as_deref(), Some("0.3.0"));

    // The health snapshot is parsed for persistence.
    let health = health.expect("health snapshot present");
    assert_eq!(health.status, "ok");
    assert!(health.db_ok);
}

// ---------------------------------------------------------------------------
// T4 — non-conforming gateways → flagged, not trusted
// ---------------------------------------------------------------------------

#[test]
fn t4_malformed_records_envelope_is_flagged() {
    let stub = start_stub(StubConfig {
        records: Reply::ok_json("{}"), // 200 but not a valid list envelope
        ..StubConfig::conforming()
    });
    let client = build_client(&stub.base_url, Some("k".to_string())).unwrap();
    let fetcher = fetcher_for(&stub.base_url, &client, true);
    let (report, _) = probe::run_probe(&fetcher, &stub.base_url, true, 1);
    assert!(!report.conforming);
    assert_eq!(verdict_of(&report, "records-read"), ProbeVerdict::Fail);
    assert_eq!(report.badge.overall, ProbeVerdict::Fail);
}

#[test]
fn t4_unreachable_health_is_flagged() {
    let stub = start_stub(StubConfig {
        health: Reply::status_json(500, "not json"), // 500 — rejected by health accept
        ..StubConfig::conforming()
    });
    let client = build_client(&stub.base_url, Some("k".to_string())).unwrap();
    let fetcher = fetcher_for(&stub.base_url, &client, true);
    let (report, health) = probe::run_probe(&fetcher, &stub.base_url, true, 1);
    assert!(!report.conforming);
    assert_eq!(verdict_of(&report, "health"), ProbeVerdict::Fail);
    assert!(health.is_none());
}

#[test]
fn t4_non_json_openapi_is_flagged() {
    let stub = start_stub(StubConfig {
        openapi: Reply::ok_garbage(), // 200 text/plain garbage
        ..StubConfig::conforming()
    });
    let client = build_client(&stub.base_url, Some("k".to_string())).unwrap();
    let fetcher = fetcher_for(&stub.base_url, &client, true);
    let (report, _) = probe::run_probe(&fetcher, &stub.base_url, true, 1);
    assert!(!report.conforming);
    assert_eq!(verdict_of(&report, "openapi"), ProbeVerdict::Fail);
    // No capabilities are claimed when the contract did not parse.
    assert!(!report.badge.storage);
    assert!(!report.badge.looks_like_label309);
}

#[test]
fn t4_non_http_scheme_url_is_rejected_before_any_request() {
    // A non-http(s) scheme fails the gateway-URL gate; no client is even built.
    // (Plain http to a remote host is NOT a violation any more — that is allowed,
    // with a UI warning, so the rejection case here is a scheme the transport
    // cannot speak.)
    let client = build_client("https://placeholder.example", None).unwrap();
    let fetcher = fetcher_for("ftp://example.com", &client, false);
    let (report, _) = probe::run_probe(&fetcher, "ftp://example.com", false, 1);
    assert!(!report.conforming);
    assert_eq!(verdict_of(&report, "url-scheme"), ProbeVerdict::Fail);
    assert_eq!(report.checks.len(), 1, "the gate short circuits the probe");
}

// ---------------------------------------------------------------------------
// T5 — a 403 on the data-plane balance is a Warn, NOT a rejected key
// ---------------------------------------------------------------------------

#[test]
fn t5_forbidden_data_plane_balance_is_a_warn_not_key_rejected() {
    // A `403` on /account/balance is treated as a generic, possibly-transient
    // gateway response — an edge/proxy policy can forbid the request without the
    // key being bad — so it must NOT latch the high-confidence `key_rejected`
    // signal: the probe Warns on balance-auth, leaves `key_rejected` false, and
    // keeps the (structurally conforming) gateway conforming. (A genuine
    // rejected-key 401 is covered by `a_balance_401_sets_key_rejected`.)
    let stub = start_stub(StubConfig {
        balance: Reply::status_json(403, r#"{"code":"forbidden"}"#),
        ..StubConfig::conforming()
    });
    let client = build_client(&stub.base_url, Some("operator-root-key".to_string())).unwrap();
    let fetcher = fetcher_for(&stub.base_url, &client, true);
    let (report, _) = probe::run_probe(&fetcher, &stub.base_url, true, 1);
    assert!(
        report.conforming,
        "a 403 must not make a conforming gateway non-conforming"
    );
    assert!(
        !report.key_rejected,
        "a 403 is not an auth rejection — key_rejected stays false"
    );
    assert_eq!(verdict_of(&report, "balance-auth"), ProbeVerdict::Warn);
}

// ---------------------------------------------------------------------------
// Probe classification: degraded ≠ untrusted, transient ≠ rejected key
// ---------------------------------------------------------------------------

#[test]
fn a_503_degraded_health_warns_but_stays_conforming() {
    // A reachable gateway reporting `503 + {"status":"degraded"}` is degraded,
    // not untrusted: health must Warn (not Fail), the body must parse so the
    // snapshot persists, and the provider must stay conforming.
    let stub = start_stub(StubConfig {
        health: Reply::status_json(
            503,
            r#"{"status":"degraded","version":"0.1.0","db_ok":false}"#,
        ),
        ..StubConfig::conforming()
    });
    let client = build_client(&stub.base_url, Some("k".to_string())).unwrap();
    let fetcher = fetcher_for(&stub.base_url, &client, true);
    let (report, health) = probe::run_probe(&fetcher, &stub.base_url, true, 1);
    assert!(
        report.conforming,
        "a degraded gateway is reachable, not untrusted"
    );
    assert_eq!(verdict_of(&report, "health"), ProbeVerdict::Warn);
    let health = health.expect("the 503 degraded body must still parse");
    assert_eq!(health.status, "degraded");
}

#[test]
fn a_records_503_is_a_warn_not_a_fail() {
    // A gated/transient non-2xx on the public index is reachable: it must Warn
    // (the gateway is responding), never the Fail that flags a non-conforming
    // gateway as if its envelope drifted.
    let stub = start_stub(StubConfig {
        records: Reply::status_json(503, r#"{"code":"unavailable"}"#),
        ..StubConfig::conforming()
    });
    let client = build_client(&stub.base_url, Some("k".to_string())).unwrap();
    let fetcher = fetcher_for(&stub.base_url, &client, true);
    let (report, _) = probe::run_probe(&fetcher, &stub.base_url, true, 1);
    assert_eq!(verdict_of(&report, "records-read"), ProbeVerdict::Warn);
    // A Warn does not flip conforming (no critical Fail).
    assert!(report.conforming);
}

#[test]
fn a_balance_500_is_a_warn_not_an_auth_failure() {
    // A transient `5xx` on the balance read is NOT a rejected key: it must Warn,
    // distinct from the `401/403` Fail. The provider stays conforming.
    let stub = start_stub(StubConfig {
        balance: Reply::status_json(500, r#"{"code":"server-error"}"#),
        ..StubConfig::conforming()
    });
    let client = build_client(&stub.base_url, Some("k".to_string())).unwrap();
    let fetcher = fetcher_for(&stub.base_url, &client, true);
    let (report, _) = probe::run_probe(&fetcher, &stub.base_url, true, 1);
    assert_eq!(verdict_of(&report, "balance-auth"), ProbeVerdict::Warn);
    assert!(
        report.conforming,
        "a transient 5xx must not flag the gateway"
    );
}

#[test]
fn a_balance_401_sets_key_rejected() {
    // A `401` is a rejected key: it sets `key_rejected` and Warns on balance-auth,
    // but does NOT flip conforming — the gateway is structurally fine, only the key
    // is bad.
    let stub = start_stub(StubConfig {
        balance: Reply::status_json(401, r#"{"code":"unauthorized"}"#),
        ..StubConfig::conforming()
    });
    let client = build_client(&stub.base_url, Some("bad-key".to_string())).unwrap();
    let fetcher = fetcher_for(&stub.base_url, &client, true);
    let (report, _) = probe::run_probe(&fetcher, &stub.base_url, true, 1);
    assert_eq!(verdict_of(&report, "balance-auth"), ProbeVerdict::Warn);
    assert!(
        report.conforming,
        "a rejected key leaves a conforming gateway conforming"
    );
    assert!(report.key_rejected, "the 401 sets key_rejected");
}

#[test]
fn a_balance_200_with_a_garbage_body_is_a_fail() {
    // A fake gateway serving 200 + a body that is not a usable balance must be
    // flagged: the malformed 2xx body Fails and flips conforming, symmetric with
    // a malformed records envelope. It must NOT be downgraded to a Warn.
    let stub = start_stub(StubConfig {
        balance: Reply::ok_garbage(), // 200 text/plain garbage
        ..StubConfig::conforming()
    });
    let client = build_client(&stub.base_url, Some("k".to_string())).unwrap();
    let fetcher = fetcher_for(&stub.base_url, &client, true);
    let (report, _) = probe::run_probe(&fetcher, &stub.base_url, true, 1);
    assert_eq!(verdict_of(&report, "balance-auth"), ProbeVerdict::Fail);
    assert!(
        !report.conforming,
        "a 200 + garbage balance must be flagged"
    );
    assert!(
        !report.key_rejected,
        "a malformed body is a conformance fail, not an auth rejection"
    );
}

// ---------------------------------------------------------------------------
// Probe safety: no key ⇒ the balance check is skipped
// ---------------------------------------------------------------------------

#[test]
fn keyless_probe_skips_balance_and_can_be_conforming() {
    let stub = start_stub(StubConfig::conforming());
    let client = build_client(&stub.base_url, None).unwrap();
    let fetcher = fetcher_for(&stub.base_url, &client, false);
    let (report, _) = probe::run_probe(&fetcher, &stub.base_url, false, 1);
    assert!(report.conforming);
    assert_eq!(verdict_of(&report, "balance-auth"), ProbeVerdict::Skipped);
}

#[test]
fn a_probe_does_without_the_key_once_the_vault_is_locked() {
    let stub = start_stub(StubConfig::conforming());
    let keyless = build_client(&stub.base_url, None).unwrap();
    let client = build_client(&stub.base_url, Some("a-bearer".to_string())).unwrap();
    let keyed = KeyedClient {
        client: &client,
        is_allowed: &|| false,
    };
    let fetcher = HttpProbeFetcher::new(&stub.base_url, &keyless, Some(keyed));
    let (report, _) = probe::run_probe(&fetcher, &stub.base_url, true, 1);
    assert!(report.conforming && !report.key_rejected);
    assert_eq!(verdict_of(&report, "balance-auth"), ProbeVerdict::Skipped);
}

// ---------------------------------------------------------------------------
// T7 — balance SSE lifecycle
// ---------------------------------------------------------------------------

/// A capturing sink that records each emitted balance and how many it has seen.
struct CountingSink {
    seen: Mutex<Vec<String>>,
    count: AtomicUsize,
}

impl CountingSink {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            seen: Mutex::new(Vec::new()),
            count: AtomicUsize::new(0),
        })
    }
    fn snapshot(&self) -> Vec<String> {
        self.seen.lock().unwrap().clone()
    }
}

impl BalanceSink for CountingSink {
    fn emit(&self, balance_usd_micros: String) {
        self.seen.lock().unwrap().push(balance_usd_micros);
        self.count.fetch_add(1, Ordering::SeqCst);
    }
}

/// An SSE stub that emits a `state` frame, a `ping`, then a `balance_changed`
/// frame, then holds the connection open until the client disconnects.
fn start_sse_stub() -> StubGateway {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind sse stub");
    let addr = listener.local_addr().unwrap();
    listener.set_nonblocking(true).unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_for_thread = Arc::clone(&stop);

    std::thread::spawn(move || {
        for stream in listener.incoming() {
            if stop_for_thread.load(Ordering::SeqCst) {
                break;
            }
            match stream {
                Ok(stream) => {
                    // See `start_stub`.
                    stream.set_nonblocking(false).expect("blocking connection");
                    std::thread::spawn(move || serve_sse(stream));
                }
                Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(_) => break,
            }
        }
    });

    StubGateway {
        base_url: format!("http://{addr}/api/v1"),
        stop,
    }
}

/// Serve one SSE connection: a 200 text/event-stream, then three frames.
fn serve_sse(mut stream: TcpStream) {
    // Read+discard the request head.
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut line = String::new();
    loop {
        line.clear();
        if reader.read_line(&mut line).unwrap_or(0) == 0 {
            return;
        }
        if line == "\r\n" || line == "\n" {
            break;
        }
    }

    let head = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\nConnection: keep-alive\r\n\r\n";
    if stream.write_all(head.as_bytes()).is_err() {
        return;
    }
    let frames = [
        "id: 10\nevent: state\ndata: {\"balance_usd_micros\":\"1250000\"}\n\n",
        "id: 11\nevent: ping\ndata: {}\n\n",
        "id: 12\nevent: balance_changed\ndata: {\"balance_usd_micros\":\"1300000\",\"amount_usd_micros\":\"50000\"}\n\n",
    ];
    for frame in frames {
        if stream.write_all(frame.as_bytes()).is_err() {
            return;
        }
        let _ = stream.flush();
        std::thread::sleep(Duration::from_millis(20));
    }
    // Hold the connection open so the reader stays connected until it is stopped.
    let mut sink = [0u8; 1];
    let _ = stream.set_read_timeout(Some(Duration::from_millis(100)));
    loop {
        match stream.read(&mut sink) {
            Ok(0) => return,
            Ok(_) => {}
            Err(ref e)
                if e.kind() == std::io::ErrorKind::WouldBlock
                    || e.kind() == std::io::ErrorKind::TimedOut =>
            {
                // keep holding
            }
            Err(_) => return,
        }
    }
}

/// Wait until `predicate` holds or the deadline passes; returns whether it held.
fn wait_until(deadline: Duration, mut predicate: impl FnMut() -> bool) -> bool {
    let start = Instant::now();
    while start.elapsed() < deadline {
        if predicate() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    predicate()
}

#[test]
fn t7_balance_stream_emits_frames_then_tears_down_on_stop() {
    let stub = start_sse_stub();
    let sink = CountingSink::new();
    // Install-then-spawn: build the handle, then start the reader on its token —
    // the same ordering the command layer uses after a successful install.
    let stream = balance_stream::new_stream("prov-1".to_string());
    balance_stream::spawn_reader(
        stream.cancel_token(),
        stub.base_url.clone(),
        Zeroizing::new("test-key".to_string()),
        Arc::clone(&sink) as Arc<dyn BalanceSink>,
    );

    // Two balance frames (state + balance_changed); the ping carries no balance.
    let got_two = wait_until(Duration::from_secs(5), || sink.snapshot().len() >= 2);
    assert!(
        got_two,
        "expected two balance frames, saw {:?}",
        sink.snapshot()
    );
    let seen = sink.snapshot();
    // String equality on the bigint strings — never a float.
    assert_eq!(seen[0], "1250000");
    assert_eq!(seen[1], "1300000");

    // Stop tears the stream down (the token cancels); no further frames.
    stream.stop();
    let count_at_stop = sink.count.load(Ordering::SeqCst);
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(
        sink.count.load(Ordering::SeqCst),
        count_at_stop,
        "no balance must be emitted after stop"
    );
}

// ---------------------------------------------------------------------------
// T6 — egress through the core / no webview HTTP
// ---------------------------------------------------------------------------

#[test]
fn t6_csp_connect_src_has_no_remote_gateway_origin() {
    // The webview must not be able to reach a gateway directly: the CSP
    // `connect-src` may name only app-local sources (`'self'`, ipc, the local ipc
    // host, stream), never a remote `http(s)://` origin. All gateway egress is
    // core-side.
    let conf = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tauri.conf.json"))
        .expect("read tauri.conf.json");
    let json: serde_json::Value = serde_json::from_str(&conf).expect("parse tauri.conf.json");
    let csp = json["app"]["security"]["csp"]
        .as_str()
        .expect("csp present");

    let connect_src = csp
        .split(';')
        .map(str::trim)
        .find(|d| d.starts_with("connect-src"))
        .expect("connect-src directive present");

    for source in connect_src.split_whitespace().skip(1) {
        // A remote origin is any http(s) URL whose host is not a loopback name.
        let is_remote = (source.starts_with("https://") || source.starts_with("http://"))
            && !source.contains("ipc.localhost")
            && !source.contains("127.0.0.1")
            && !source.contains("localhost");
        assert!(
            !is_remote,
            "connect-src must not allow a remote gateway origin: {source}"
        );
    }
}

#[test]
fn t6_egress_guard_accepts_any_http_or_https_host_and_rejects_other_schemes() {
    use cardanowall_desktop_lib::provider::egress::gateway_url_guard;
    // Any http(s) host is accepted: https remote, http loopback, http LAN (by
    // private IP or by hostname), and http to a public host (the UI warns, the
    // guard does not block).
    assert!(gateway_url_guard("https://gw.example").is_ok());
    assert!(gateway_url_guard("http://localhost:3000").is_ok());
    assert!(gateway_url_guard("http://127.0.0.1:8080").is_ok());
    assert!(gateway_url_guard("http://192.168.1.5:3000/api/v1").is_ok());
    assert!(gateway_url_guard("http://mynas:3000/api/v1").is_ok());
    assert!(gateway_url_guard("http://example.com").is_ok());
    // Only a scheme the transport cannot speak, or a malformed URL, is rejected.
    assert!(gateway_url_guard("ftp://example.com").is_err());
    assert!(gateway_url_guard("not a url").is_err());
}

#[test]
fn t7_stopping_one_stream_before_starting_another_is_clean() {
    // Model a provider switch: stop the first, start a second; the first emits
    // nothing more after its stop.
    let stub = start_sse_stub();
    let sink_a = CountingSink::new();
    let stream_a = balance_stream::new_stream("prov-a".to_string());
    balance_stream::spawn_reader(
        stream_a.cancel_token(),
        stub.base_url.clone(),
        Zeroizing::new("key-a".to_string()),
        Arc::clone(&sink_a) as Arc<dyn BalanceSink>,
    );
    assert!(wait_until(Duration::from_secs(5), || !sink_a
        .snapshot()
        .is_empty()));
    stream_a.stop();
    let a_after_stop = sink_a.count.load(Ordering::SeqCst);

    let sink_b = CountingSink::new();
    let stub_b = start_sse_stub();
    let stream_b = balance_stream::new_stream("prov-b".to_string());
    balance_stream::spawn_reader(
        stream_b.cancel_token(),
        stub_b.base_url.clone(),
        Zeroizing::new("key-b".to_string()),
        Arc::clone(&sink_b) as Arc<dyn BalanceSink>,
    );
    assert!(wait_until(Duration::from_secs(5), || !sink_b
        .snapshot()
        .is_empty()));

    // The first stream stayed quiet after its stop while the second ran.
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(sink_a.count.load(Ordering::SeqCst), a_after_stop);
    stream_b.stop();
}
