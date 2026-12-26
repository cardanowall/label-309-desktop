//! Telemetry-off posture assertion.
//!
//! The desktop binary ships with no crash reporter, error DSN, analytics beacon,
//! or telemetry SDK. This lives as an integration test (not a unit test inside
//! `lib.rs`) on purpose: it scans the crate manifest and the wiring source for
//! telemetry-crate tokens, and a unit test in `lib.rs` would match its own token
//! literals and the doc paragraph that names the very things it forbids. From
//! here, the test file's own literals are not part of the scanned source, so the
//! scan is honest.

/// Telemetry SDK / reporter crate names. A real crash reporter, error DSN
/// uploader, or analytics beacon needs one of these as a dependency, and any init
/// call would name the crate — so their total absence from the manifest and the
/// (comment-stripped) wiring source proves the posture, and a future
/// reintroduction fails the build.
const TELEMETRY_TOKENS: &[&str] = &[
    "sentry",
    "glitchtip",
    "opentelemetry",
    "datadog",
    "bugsnag",
    "rollbar",
    "posthog",
];

#[test]
fn the_manifest_carries_no_telemetry_dependency() {
    let manifest = include_str!("../Cargo.toml").to_ascii_lowercase();
    for token in TELEMETRY_TOKENS {
        assert!(
            !manifest.contains(token),
            "Cargo.toml must declare no telemetry dependency, but found `{token}`"
        );
    }
}

#[test]
fn no_source_file_makes_a_telemetry_init_call() {
    // Scan EVERY `.rs` file under `src/`, not just the wiring module: a telemetry
    // init could live anywhere. Strip comment lines first — the telemetry-OFF
    // posture doc in `lib.rs` legitimately NAMES these crates while asserting their
    // absence, so only executable code is scanned. A real init call is code (not a
    // comment) and would name the crate it initialises, so the tokens' absence from
    // the code of every source file proves no init anywhere. (This test file lives
    // under `tests/`, not `src/`, so its own token literals are never scanned.)
    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut stack = vec![src];
    let mut scanned = 0usize;
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).expect("read src dir") {
            let path = entry.expect("dir entry").path();
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            if path.extension().and_then(|e| e.to_str()) != Some("rs") {
                continue;
            }
            let code: String = std::fs::read_to_string(&path)
                .expect("read source file")
                .lines()
                .filter(|line| !line.trim_start().starts_with("//"))
                .collect::<Vec<_>>()
                .join("\n")
                .to_ascii_lowercase();
            for token in TELEMETRY_TOKENS {
                assert!(
                    !code.contains(token),
                    "{}: source must make no telemetry-init call, but found `{token}`",
                    path.display()
                );
            }
            scanned += 1;
        }
    }
    assert!(
        scanned > 0,
        "the telemetry scan must cover at least one source file"
    );
}
