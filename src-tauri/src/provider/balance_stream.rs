//! The balance SSE reader: a dedicated long-lived task that streams the
//! gateway's account balance to the UI.
//!
//! ## Why a dedicated task, not the worker pool
//!
//! The blocking worker pool is bounded; a long-lived SSE reader that occupied a
//! pool permit for the stream's whole lifetime would starve the one-shot probe
//! and balance reads. So the reader runs on its own thread with its own blocking
//! `reqwest` client, governed by a [`CancellationToken`] held in the app state.
//! Only the one-shot reads go through the pool.
//!
//! ## Why the SSE wire loop is hand-rolled here
//!
//! The SDK has no account-balance subscription (its account surface is
//! request/response only; the only SDK event stream is the per-record PoE
//! stream, which the Sent lifecycle tracker consumes). So this module owns its
//! own wire loop — connect through the hardened egress ([`super::egress`]),
//! parse SSE frames with a bounded per-line and per-event memory cap, resume
//! from the last-seen `id` on reconnect, back off with full jitter, and break
//! out of an in-flight read promptly when the token fires — alongside the
//! balance-specific dispatch. It is the only self-built SSE consumer in the
//! app.
//!
//! A stream that falls silent is given up after a few missed pings
//! ([`egress::SSE_IDLE_TIMEOUT`]); the reconnect is lossless via `Last-Event-ID`
//! resume.
//!
//! ## Lifecycle
//!
//! A [`ProviderBalanceStream`] is started when a provider becomes active AND the
//! vault is unlocked AND that provider has a key. It is stopped — its token
//! cancelled, its thread abandoned to drain — when the active provider switches,
//! the key is cleared, the provider is deleted, or **the vault locks**. The
//! cancellation breaks the reconnect backoff immediately, so a lock tears the
//! stream down promptly. It also ends by itself when the gateway refuses the key:
//! asking again with the same key changes nothing, and a new key starts a new stream.
//!
//! ## Wire shape
//!
//! The gateway's `GET {base}/account/balance/events` is a multiplexed account
//! stream: standard SSE frames `id: <subject_seq>`, `event: <name>`,
//! `data: <json>`. The reader dispatches on the event NAME and reads
//! `balance_usd_micros` only from `state` (initial snapshot) and `balance_changed`
//! (live) frames; `storage_upload_failed` and `ping` carry no balance and are
//! ignored. A frame whose `data` lacks `balance_usd_micros` is skipped, never an
//! error.

use std::io::{BufRead, BufReader};
use std::sync::Arc;

use zeroize::Zeroizing;

use crate::provider::client::is_amount;
use crate::provider::egress;
use crate::worker::CancellationToken;

/// The SSE event names that carry a balance. Other names are ignored.
const EVENT_STATE: &str = "state";
const EVENT_BALANCE_CHANGED: &str = "balance_changed";

/// A sink the reader pushes each balance update to. Abstracted from Tauri so the
/// reader is testable without a running app; production wraps an emit closure.
pub trait BalanceSink: Send + Sync + 'static {
    /// Deliver a new balance (the raw decimal micro-USD string) for the provider.
    fn emit(&self, balance_usd_micros: String);
}

/// A `BalanceSink` backed by a closure.
pub struct FnSink<F: Fn(String) + Send + Sync + 'static>(pub F);

impl<F: Fn(String) + Send + Sync + 'static> BalanceSink for FnSink<F> {
    fn emit(&self, balance_usd_micros: String) {
        (self.0)(balance_usd_micros);
    }
}

/// A live balance stream handle. Dropping it does NOT stop the reader; call
/// [`ProviderBalanceStream::stop`] (the app state always does so explicitly).
pub struct ProviderBalanceStream {
    provider_id: String,
    cancel: CancellationToken,
}

impl ProviderBalanceStream {
    /// The provider this stream belongs to.
    #[must_use]
    pub fn provider_id(&self) -> &str {
        &self.provider_id
    }

    /// Stop the stream: cancel the reader's token so its reconnect loop and any
    /// in-flight read break out at the next boundary. The reader thread is
    /// abandoned to drain (a blocking socket read cannot be force-killed), but it
    /// holds the cancelled token and emits nothing further.
    pub fn stop(&self) {
        self.cancel.cancel();
    }

    /// The handle's cancellation token. The caller installs the handle under the
    /// generation guard first, then hands this same token to [`spawn_reader`], so
    /// a `lock` that refuses (or later cancels) the installed handle also tears
    /// down the reader sharing the token.
    #[must_use]
    pub fn cancel_token(&self) -> CancellationToken {
        self.cancel.clone()
    }
}

impl Drop for ProviderBalanceStream {
    fn drop(&mut self) {
        // Defence in depth: a handle dropped without an explicit stop still
        // cancels, so a stream can never outlive its handle.
        self.cancel.cancel();
    }
}

/// A stream of the balance on the gateway `provider_id`. Its reader is started apart, with
/// [`spawn_reader`], once the stream is where a lock finds it.
#[must_use]
pub fn new_stream(provider_id: String) -> ProviderBalanceStream {
    ProviderBalanceStream {
        provider_id,
        cancel: CancellationToken::new(),
    }
}

/// Spawn the SSE reader on a dedicated thread, governed by `cancel` (the token of
/// an already-installed [`ProviderBalanceStream`]).
///
/// `base_url` and `api_key` configure the connection; `sink` receives each balance
/// update. The token is shared with the installed handle, so a `lock` (which
/// cancels the installed handle) tears this reader down too: the loop re-checks
/// the token before each frame is dispatched, so a reader whose token is
/// already cancelled exits without connecting or emitting.
///
/// `api_key` is a [`Zeroizing<String>`]: the reader thread owns it for the
/// stream's whole lifetime and it is wiped on drop.
pub fn spawn_reader(
    cancel: CancellationToken,
    base_url: String,
    api_key: Zeroizing<String>,
    sink: Arc<dyn BalanceSink>,
) {
    std::thread::spawn(move || {
        run_reader(&base_url, &api_key, &cancel, &*sink);
    });
}

/// The reader: stream balance frames through the SSE loop until the token
/// cancels. Each completed frame is dispatched to the balance sink; the loop
/// owns the reconnect, backoff, and `Last-Event-ID` resume.
fn run_reader(base_url: &str, api_key: &str, cancel: &CancellationToken, sink: &dyn BalanceSink) {
    run_sse_loop(
        cancel,
        base_url,
        api_key,
        "/account/balance/events",
        |event| dispatch(event, cancel, sink),
    );
}

/// Dispatch a completed event: emit a balance for `state`/`balance_changed`
/// frames that carry one. Returns the flow signal the SSE loop acts on —
/// [`SseFlow::Continue`] when a usable balance was emitted (resets backoff),
/// [`SseFlow::Idle`] otherwise.
///
/// Re-checks `cancel` immediately before emitting (in addition to the loop's
/// own pre-dispatch check): a stream stopped while this frame was in flight
/// must NOT push a balance after its token cancelled.
fn dispatch(event: &SseEvent, cancel: &CancellationToken, sink: &dyn BalanceSink) -> SseFlow {
    // Only `state` and `balance_changed` carry a balance.
    match event.event.as_deref() {
        Some(EVENT_STATE) | Some(EVENT_BALANCE_CHANGED) => {
            if let Some(balance) = parse_balance(&event.data) {
                if cancel.is_cancelled() {
                    return SseFlow::Idle;
                }
                sink.emit(balance);
                return SseFlow::Continue;
            }
            // A balance-bearing event whose data lacks the field is skipped, not an
            // error, but it still counts as a live connection.
            SseFlow::Continue
        }
        // `ping`, `storage_upload_failed`, and any other name carry no balance.
        _ => SseFlow::Idle,
    }
}

/// Extract `balance_usd_micros` from an event's `data` JSON, if it is there and an
/// amount. Never coerces a numeric type; the wire form is a decimal string.
fn parse_balance(data: &str) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(data).ok()?;
    let balance = value.get("balance_usd_micros")?.as_str()?;
    is_amount(balance).then(|| balance.to_string())
}

// ---------------------------------------------------------------------------
// The SSE wire loop: connect, parse, resume, back off
// ---------------------------------------------------------------------------

/// The maximum length of a single SSE line. A line buffers until its terminating
/// `\n`; without a bound a hostile gateway could stream one endless "line" and
/// force unbounded memory growth. 64 KiB is far above any honest SSE field.
const MAX_SSE_LINE_BYTES: usize = 64 * 1024;

/// The maximum cumulative `data` payload of a single SSE event. Multiple `data:`
/// lines concatenate; this caps the total so a flood of `data` lines (each under
/// the line cap) cannot grow the event unbounded. 256 KiB is far above any honest
/// frame; overrunning it drops the connection.
const MAX_SSE_EVENT_BYTES: usize = 256 * 1024;

/// Reconnect backoff schedule (milliseconds), indexed by attempt then capped.
/// Full jitter is applied on top so a fleet of clients does not reconnect in
/// lockstep after a gateway blip.
const BACKOFF_MS: [u64; 5] = [1_000, 2_000, 5_000, 15_000, 30_000];

/// One parsed SSE event: its optional id, optional name, and accumulated data.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct SseEvent {
    /// The `id:` field, when present (the gateway emits the integer `subject_seq`).
    id: Option<String>,
    /// The `event:` name, when present.
    event: Option<String>,
    /// The concatenated `data:` lines (joined with `\n`, per the SSE spec).
    data: String,
}

/// What the per-event handler decides about one completed frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SseFlow {
    /// Keep streaming; the frame was a usable, live one (resets the backoff).
    Continue,
    /// Keep streaming; the frame carried nothing usable (e.g. a `ping`). It does
    /// not, on its own, count as a live connection for backoff-reset purposes.
    Idle,
}

/// Run the reconnect loop against `{base_url}{path}`, parsing SSE frames and
/// handing each completed event to `on_event`, until the token cancels.
///
/// `api_key` is the bearer used for every (re)connect. The reader resumes from
/// the last-seen SSE `id` via `Last-Event-ID`. `on_event` runs on this reader
/// thread for each frame; it must not block on the session lock or long I/O
/// (the balance dispatch does only a cheap event emit). The reader re-checks
/// `cancel` immediately before invoking `on_event`, so a stopped reader never
/// delivers a frame after its token fired.
fn run_sse_loop<F>(
    cancel: &CancellationToken,
    base_url: &str,
    api_key: &str,
    path: &str,
    mut on_event: F,
) where
    F: FnMut(&SseEvent) -> SseFlow,
{
    let mut last_event_id: Option<String> = None;
    let mut attempt: usize = 0;

    while !cancel.is_cancelled() {
        match connect_and_stream(
            base_url,
            api_key,
            path,
            cancel,
            &mut last_event_id,
            &mut on_event,
        ) {
            StreamEnd::Cancelled | StreamEnd::Refused => return,
            StreamEnd::Disconnected => attempt = attempt.saturating_add(1),
            // Streamed at least one usable frame: reset the backoff so a long-lived
            // connection that blips does not inherit a long delay.
            StreamEnd::Connected => attempt = 0,
        }
        if cancel.is_cancelled() {
            return;
        }
        backoff_sleep(attempt, cancel);
    }
}

/// Why a single connection attempt ended.
enum StreamEnd {
    /// The token was cancelled.
    Cancelled,
    /// The gateway does not accept the key.
    Refused,
    /// The connection could not be established, or dropped before a usable frame.
    Disconnected,
    /// The connection streamed at least one usable frame.
    Connected,
}

/// Open one SSE connection and stream frames until it ends or is cancelled.
fn connect_and_stream<F>(
    base_url: &str,
    api_key: &str,
    path: &str,
    cancel: &CancellationToken,
    last_event_id: &mut Option<String>,
    on_event: &mut F,
) -> StreamEnd
where
    F: FnMut(&SseEvent) -> SseFlow,
{
    // Re-apply the gateway-URL gate at this egress sink before connecting: the base
    // URL was gated at save time, but a stored row is re-checked at the boundary.
    if egress::gateway_url_guard(base_url).is_err() {
        return StreamEnd::Disconnected;
    }
    let client = match egress::build_stream_client(base_url) {
        Ok(c) => c,
        Err(_) => return StreamEnd::Disconnected,
    };
    let url = format!("{base_url}{path}");
    let mut request = client
        .get(&url)
        .header("accept", "text/event-stream")
        .header("authorization", format!("Bearer {api_key}"));
    if let Some(id) = last_event_id.as_deref() {
        request = request.header("last-event-id", id);
    }

    let response = match request.send() {
        Ok(r) if r.status().is_success() => r,
        Ok(r) if r.status().as_u16() == 401 => return StreamEnd::Refused,
        // Any other status may pass, a 403 too: a proxy on the way can answer it with
        // the key being good. So may a transport error. Let the backoff retry.
        _ => return StreamEnd::Disconnected,
    };

    let mut connected = false;
    let mut reader = BufReader::new(response);
    let mut current = SseEvent::default();
    let mut line = Vec::new();

    loop {
        if cancel.is_cancelled() {
            return StreamEnd::Cancelled;
        }
        line.clear();
        match read_capped_line(&mut reader, &mut line) {
            ReadLine::Eof => break,
            ReadLine::Line => {}
            // A read error, timeout, or an over-cap line: drop the connection and
            // reconnect rather than buffer unbounded memory.
            ReadLine::Error | ReadLine::TooLong => break,
        }

        let Ok(text) = std::str::from_utf8(&line) else {
            continue;
        };
        let trimmed = text.trim_end_matches(['\r', '\n']);

        // A blank line terminates an event: advance the resume id, then dispatch.
        if trimmed.is_empty() {
            if let Some(id) = &current.id {
                *last_event_id = Some(id.clone());
            }
            // Re-check the token immediately before the handler so a stopped reader
            // never delivers a frame after cancellation.
            if cancel.is_cancelled() {
                return StreamEnd::Cancelled;
            }
            match on_event(&current) {
                SseFlow::Continue => connected = true,
                SseFlow::Idle => {}
            }
            current = SseEvent::default();
            continue;
        }

        // Cap the cumulative event data: a flood of `data:` lines must not grow one
        // event unbounded.
        if !apply_field(&mut current, trimmed) {
            break;
        }
    }

    if connected {
        StreamEnd::Connected
    } else {
        StreamEnd::Disconnected
    }
}

/// The outcome of one capped line read.
enum ReadLine {
    /// A full line (up to and including its `\n`, or a final line at EOF) was read.
    Line,
    /// The stream ended cleanly with no further bytes.
    Eof,
    /// A read error.
    Error,
    /// The line exceeded [`MAX_SSE_LINE_BYTES`] before a `\n` was seen.
    TooLong,
}

/// Read one `\n`-terminated line into `out`, aborting if it exceeds
/// [`MAX_SSE_LINE_BYTES`]. Unlike [`BufRead::read_line`] this bounds the memory a
/// single line can consume so a hostile gateway cannot force unbounded growth by
/// withholding the newline.
fn read_capped_line<R: BufRead>(reader: &mut R, out: &mut Vec<u8>) -> ReadLine {
    loop {
        let available = match reader.fill_buf() {
            Ok(buf) => buf,
            Err(ref e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return ReadLine::Error,
        };
        if available.is_empty() {
            return if out.is_empty() {
                ReadLine::Eof
            } else {
                ReadLine::Line
            };
        }
        match available.iter().position(|&b| b == b'\n') {
            Some(idx) => {
                if out.len() + idx + 1 > MAX_SSE_LINE_BYTES {
                    return ReadLine::TooLong;
                }
                out.extend_from_slice(&available[..=idx]);
                reader.consume(idx + 1);
                return ReadLine::Line;
            }
            None => {
                if out.len() + available.len() > MAX_SSE_LINE_BYTES {
                    return ReadLine::TooLong;
                }
                out.extend_from_slice(available);
                let consumed = available.len();
                reader.consume(consumed);
            }
        }
    }
}

/// Apply one SSE field line to the in-progress event. Returns `false` if a `data`
/// line would push the event's cumulative payload past [`MAX_SSE_EVENT_BYTES`] —
/// the caller then drops the connection rather than keep buffering.
fn apply_field(event: &mut SseEvent, line: &str) -> bool {
    // A comment line (starts with ':') is ignored.
    if line.starts_with(':') {
        return true;
    }
    let (field, value) = match line.split_once(':') {
        Some((f, v)) => (f, v.strip_prefix(' ').unwrap_or(v)),
        None => (line, ""),
    };
    match field {
        "id" => event.id = Some(value.to_string()),
        "event" => event.event = Some(value.to_string()),
        "data" => {
            let join = usize::from(!event.data.is_empty());
            if event.data.len() + join + value.len() > MAX_SSE_EVENT_BYTES {
                return false;
            }
            if join == 1 {
                event.data.push('\n');
            }
            event.data.push_str(value);
        }
        // `retry` and any unknown field are ignored.
        _ => {}
    }
    true
}

/// Sleep the backoff for `attempt`, with full jitter, breakable by cancellation.
/// A cancelled token returns immediately so a lock tears the reader down at once.
fn backoff_sleep(attempt: usize, cancel: &CancellationToken) {
    let idx = attempt.min(BACKOFF_MS.len() - 1);
    let cap = BACKOFF_MS[idx];
    let delay = full_jitter(cap);
    let mut remaining = delay;
    let slice = std::time::Duration::from_millis(50);
    while remaining > std::time::Duration::ZERO {
        if cancel.is_cancelled() {
            return;
        }
        let step = remaining.min(slice);
        std::thread::sleep(step);
        remaining = remaining.saturating_sub(step);
    }
}

/// Full jitter over `[0, cap_ms]`, derived from a cheap process-local source so
/// the reader needs no RNG dependency. The exact distribution is unimportant; the
/// point is only to break lockstep reconnects.
fn full_jitter(cap_ms: u64) -> std::time::Duration {
    if cap_ms == 0 {
        return std::time::Duration::ZERO;
    }
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos() as u64)
        .unwrap_or(0);
    let jittered = nanos % (cap_ms + 1);
    std::time::Duration::from_millis(jittered)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Mutex;

    /// A capturing sink for the dispatch tests.
    struct CaptureSink(Mutex<Vec<String>>);

    impl BalanceSink for CaptureSink {
        fn emit(&self, balance_usd_micros: String) {
            self.0.lock().unwrap().push(balance_usd_micros);
        }
    }

    fn ev(id: &str, name: &str, data: &str) -> SseEvent {
        SseEvent {
            id: Some(id.to_string()),
            event: Some(name.to_string()),
            data: data.to_string(),
        }
    }

    #[test]
    fn state_and_balance_changed_emit_the_balance() {
        let sink = CaptureSink(Mutex::new(Vec::new()));
        let cancel = CancellationToken::new();
        assert_eq!(
            dispatch(
                &ev("10", "state", r#"{"balance_usd_micros":"1250000"}"#),
                &cancel,
                &sink
            ),
            SseFlow::Continue
        );
        assert_eq!(
            dispatch(
                &ev(
                    "11",
                    "balance_changed",
                    r#"{"balance_usd_micros":"1300000","amount_usd_micros":"50000"}"#
                ),
                &cancel,
                &sink
            ),
            SseFlow::Continue
        );
        assert_eq!(
            sink.0.into_inner().unwrap(),
            vec!["1250000".to_string(), "1300000".to_string()]
        );
    }

    #[test]
    fn ping_and_upload_failed_emit_nothing() {
        let sink = CaptureSink(Mutex::new(Vec::new()));
        let cancel = CancellationToken::new();
        assert_eq!(
            dispatch(&ev("5", "ping", "{}"), &cancel, &sink),
            SseFlow::Idle
        );
        assert_eq!(
            dispatch(
                &ev("6", "storage_upload_failed", r#"{"upload_id":"x"}"#),
                &cancel,
                &sink
            ),
            SseFlow::Idle
        );
        assert!(sink.0.into_inner().unwrap().is_empty());
    }

    #[test]
    fn balance_event_without_the_field_is_skipped_not_an_error() {
        let sink = CaptureSink(Mutex::new(Vec::new()));
        let cancel = CancellationToken::new();
        // No balance field: counts as a live connection (Continue) but emits
        // nothing.
        assert_eq!(
            dispatch(
                &ev("1", "balance_changed", r#"{"amount_usd_micros":"50000"}"#),
                &cancel,
                &sink
            ),
            SseFlow::Continue
        );
        assert!(sink.0.into_inner().unwrap().is_empty());
    }

    #[test]
    fn a_balance_is_a_text_with_an_amount_and_nothing_else() {
        // A hostile/buggy gateway sending a number must not be coerced to a string, and
        // what it says in words is not shown as an amount.
        assert_eq!(parse_balance(r#"{"balance_usd_micros":1250000}"#), None);
        for text in [
            "",
            "-5",
            "+5",
            "1.5",
            "0x10",
            "Pay at evil.example",
            &"9".repeat(30),
        ] {
            let data = serde_json::json!({ "balance_usd_micros": text }).to_string();
            assert_eq!(parse_balance(&data), None, "{text}");
        }
        assert_eq!(
            parse_balance(r#"{"balance_usd_micros":"1250000"}"#),
            Some("1250000".to_string())
        );
    }

    #[test]
    fn a_cancelled_token_suppresses_the_emit() {
        // A balance frame that would normally emit must NOT reach the sink once the
        // stream's token is cancelled (emit-after-cancel / stale-cross emit).
        let sink = CaptureSink(Mutex::new(Vec::new()));
        let cancel = CancellationToken::new();
        cancel.cancel();
        let flow = dispatch(
            &ev("7", "balance_changed", r#"{"balance_usd_micros":"999"}"#),
            &cancel,
            &sink,
        );
        assert_eq!(flow, SseFlow::Idle, "a cancelled dispatch reports no emit");
        assert!(
            sink.0.into_inner().unwrap().is_empty(),
            "no balance must be emitted after cancel"
        );
    }

    #[test]
    fn stop_cancels_the_token() {
        let stream = new_stream("p".to_string());
        assert_eq!(stream.provider_id(), "p");
        assert!(!stream.cancel_token().is_cancelled());
        stream.stop();
        assert!(stream.cancel.is_cancelled());
    }

    #[test]
    fn a_reader_spawned_with_a_cancelled_token_exits_without_emitting() {
        // The install-then-spawn ordering: if the handle's token was cancelled
        // before the reader is spawned (a refused install), the reader must exit at
        // the top of its loop without ever connecting or emitting. Point it at an
        // unroutable address so a stray connect would hang rather than emit.
        let sink = Arc::new(CaptureSink(Mutex::new(Vec::new())));
        let handle = new_stream("p".to_string());
        let token = handle.cancel_token();
        token.cancel();
        spawn_reader(
            token,
            "http://127.0.0.1:1".to_string(),
            Zeroizing::new("k".to_string()),
            Arc::clone(&sink) as Arc<dyn BalanceSink>,
        );
        std::thread::sleep(std::time::Duration::from_millis(200));
        let emitted = sink.0.lock().unwrap().clone();
        assert!(
            emitted.is_empty(),
            "a reader with a pre-cancelled token must not emit, saw {emitted:?}"
        );
    }

    /// A gateway that answers every request with `status`, and how often it was asked.
    fn gateway_answering(status: &'static str) -> (String, Arc<AtomicUsize>) {
        use std::io::Write as _;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let base_url = format!("http://{}", listener.local_addr().expect("address"));
        let asked = Arc::new(AtomicUsize::new(0));
        let counter = asked.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                let mut request = BufReader::new(stream.try_clone().expect("clone"));
                let mut line = String::new();
                while request.read_line(&mut line).is_ok_and(|read| read > 2) {
                    line.clear();
                }
                counter.fetch_add(1, Ordering::SeqCst);
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status}\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
                );
            }
        });
        (base_url, asked)
    }

    #[test]
    fn a_refused_key_is_not_tried_again_but_a_passing_trouble_is() {
        use std::time::{Duration, Instant};
        for (status, ends) in [
            ("401 Unauthorized", true),
            ("403 Forbidden", false),
            ("503 Service Unavailable", false),
        ] {
            let (base_url, asked) = gateway_answering(status);
            let cancel = CancellationToken::new();
            let reader = std::thread::spawn({
                let cancel = cancel.clone();
                move || run_reader(&base_url, "key", &cancel, &FnSink(|_| {}))
            });
            // The first pause is two seconds at most.
            let deadline = Instant::now() + Duration::from_secs(10);
            while !reader.is_finished()
                && asked.load(Ordering::SeqCst) < 2
                && Instant::now() < deadline
            {
                std::thread::sleep(Duration::from_millis(10));
            }
            assert_eq!(reader.is_finished(), ends, "{status}");
            assert_eq!(asked.load(Ordering::SeqCst) == 1, ends, "{status}");
            cancel.cancel();
            reader.join().expect("the reader ends");
        }
    }

    #[test]
    fn fn_sink_forwards_to_the_closure() {
        let count = Arc::new(AtomicUsize::new(0));
        let count2 = Arc::clone(&count);
        let sink = FnSink(move |_balance: String| {
            count2.fetch_add(1, Ordering::SeqCst);
        });
        sink.emit("1".to_string());
        sink.emit("2".to_string());
        assert_eq!(count.load(Ordering::SeqCst), 2);
    }

    // --- the SSE wire loop ---------------------------------------------------

    #[test]
    fn field_parser_handles_multiline_data_and_comments() {
        let mut ev = SseEvent::default();
        apply_field(&mut ev, ": this is a comment");
        apply_field(&mut ev, "event: balance_changed");
        apply_field(&mut ev, "id: 42");
        apply_field(&mut ev, "data: line one");
        apply_field(&mut ev, "data: line two");
        assert_eq!(ev.event.as_deref(), Some("balance_changed"));
        assert_eq!(ev.id.as_deref(), Some("42"));
        assert_eq!(ev.data, "line one\nline two");
    }

    #[test]
    fn field_parser_strips_only_one_leading_space() {
        let mut ev = SseEvent::default();
        apply_field(&mut ev, "data:  two-leading-spaces");
        assert_eq!(ev.data, " two-leading-spaces");
    }

    #[test]
    fn an_over_long_line_aborts_the_read_instead_of_growing_memory() {
        let hostile = vec![b'a'; MAX_SSE_LINE_BYTES + 1];
        let mut reader = BufReader::new(Cursor::new(hostile));
        let mut out = Vec::new();
        assert!(matches!(
            read_capped_line(&mut reader, &mut out),
            ReadLine::TooLong
        ));
        assert!(out.len() <= MAX_SSE_LINE_BYTES);
    }

    #[test]
    fn the_capped_reader_reads_normal_lines_and_eof() {
        let mut reader = BufReader::new(Cursor::new(b"id: 9\ndata: x\n\n".to_vec()));
        let mut out = Vec::new();
        assert!(matches!(
            read_capped_line(&mut reader, &mut out),
            ReadLine::Line
        ));
        assert_eq!(out, b"id: 9\n");
        out.clear();
        assert!(matches!(
            read_capped_line(&mut reader, &mut out),
            ReadLine::Line
        ));
        assert_eq!(out, b"data: x\n");
        out.clear();
        assert!(matches!(
            read_capped_line(&mut reader, &mut out),
            ReadLine::Line
        ));
        assert_eq!(out, b"\n");
        out.clear();
        assert!(matches!(
            read_capped_line(&mut reader, &mut out),
            ReadLine::Eof
        ));
    }

    #[test]
    fn apply_field_caps_cumulative_event_data() {
        let mut ev = SseEvent::default();
        let big = "x".repeat(MAX_SSE_EVENT_BYTES - 10);
        assert!(apply_field(&mut ev, &format!("data: {big}")));
        let more = "y".repeat(100);
        assert!(!apply_field(&mut ev, &format!("data: {more}")));
    }

    #[test]
    fn full_jitter_stays_within_the_cap() {
        for _ in 0..50 {
            assert!(full_jitter(1000) <= std::time::Duration::from_millis(1000));
        }
        assert_eq!(full_jitter(0), std::time::Duration::ZERO);
    }

    #[test]
    fn backoff_breaks_immediately_on_cancel() {
        let cancel = CancellationToken::new();
        cancel.cancel();
        let start = std::time::Instant::now();
        backoff_sleep(4, &cancel);
        assert!(start.elapsed() < std::time::Duration::from_millis(200));
    }
}
