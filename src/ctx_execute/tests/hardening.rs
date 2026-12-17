//! G3 iteration 2 hardening tests (F1–F4) + G1b env isolation (R1+R2).
//!
//! Covers:
//! * F1 — `RLIMIT_AS = 256 MiB` applied on Linux (cfg-gated).
//! * F2 — stdout capture bounded at 1 MiB per stream.
//! * F3 — timeout kills the full descendant process group (Unix).
//! * F4 — `timeout_ms ∈ 1..=MAX_TIMEOUT_MS` validated (`0` + `u64::MAX`).
//! * R1+R2 — sandbox does not inherit arbitrary parent env;
//!   PATH/LANG/TERM/HOME allowlist only.

use serde_json::Value;

use super::{
    ctx_execute, req_raw, test_origin, ExecuteError, HandleStore, InMemoryHandleStore, PayloadMode,
    ScriptLang,
};

/// RAII helper: sets a process-global env var on `set` and unconditionally
/// removes it on drop (including on panic). Pairs with `#[serial]` to keep
/// concurrent tests from observing each other's mutations under
/// `cargo test`'s default multi-thread runner.
struct EnvGuard {
    key: &'static str,
}

impl EnvGuard {
    fn set(key: &'static str, value: &str) -> Self {
        std::env::set_var(key, value);
        Self { key }
    }
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        std::env::remove_var(self.key);
    }
}

/// F4: handler must reject `timeout_ms = 0` with `InvalidRequest`.
#[test]
fn test_ctx_execute_rejects_timeout_zero() {
    let store = InMemoryHandleStore::new();
    let err = ctx_execute(req_raw(ScriptLang::Bash, "true", 0), &store, test_origin())
        .expect_err("timeout_ms = 0 must be rejected");
    assert!(
        matches!(err, ExecuteError::InvalidRequest(_)),
        "expected InvalidRequest for timeout_ms=0, got {err:?}"
    );
}

/// F4: handler must reject `timeout_ms = u64::MAX` (guards the sandbox
/// against `Instant + Duration` overflow panic).
#[test]
fn test_ctx_execute_rejects_timeout_u64_max() {
    let store = InMemoryHandleStore::new();
    let err = ctx_execute(
        req_raw(ScriptLang::Bash, "true", u64::MAX),
        &store,
        test_origin(),
    )
    .expect_err("timeout_ms = u64::MAX must be rejected");
    assert!(
        matches!(err, ExecuteError::InvalidRequest(_)),
        "expected InvalidRequest for timeout_ms=u64::MAX, got {err:?}"
    );
}

/// F2: stdout is capped at 1 MiB per stream with an in-band truncation
/// marker; before the fix `read_to_string` grew unboundedly.
#[test]
fn test_ctx_execute_bounds_stdout_capture_at_1mib() {
    let store = InMemoryHandleStore::new();
    // 2 MB of `a` bytes (no newlines) — unambiguously exceeds 1 MiB.
    let req = req_raw(
        ScriptLang::Bash,
        "yes a | tr -d ' \\n' | head -c 2000000",
        15_000,
    );
    let res = ctx_execute(req, &store, test_origin())
        .expect("chunked capture must succeed with truncation, not error");

    // 2 MB stdout → past the 4 KiB inline threshold → handle mode.
    assert_eq!(res.envelope.payload.mode, PayloadMode::Handle);
    let doc_id = res.envelope.payload.doc_id.as_ref().expect("handle doc_id");
    let fetched = store.fetch(doc_id).expect("fetch ok").expect("resolvable");
    let stdout = fetched.get("stdout").and_then(Value::as_str).expect("str");

    const CAP: usize = 1 << 20;
    let len = stdout.len();
    assert!(len >= CAP, "stdout must be ≥1 MiB, got {len}");
    assert!(len < CAP + 128, "stdout must be ≤1 MiB+marker, got {len}");
    assert!(
        stdout.contains("[truncated at 1048576 bytes]"),
        "marker missing; tail: {:?}",
        &stdout[len.saturating_sub(80)..]
    );
}

/// F1: `RLIMIT_AS = 256 MiB` is applied on Linux (deterministic
/// `getrlimit` observation). Darwin lacks a portable equivalent — see
/// `sandbox.rs` module docs.
#[cfg(target_os = "linux")]
#[test]
fn test_ctx_execute_applies_memory_cap_256mb() {
    let store = InMemoryHandleStore::new();
    let req = req_raw(
        ScriptLang::Python,
        "import resource; s, h = resource.getrlimit(resource.RLIMIT_AS); print(f'{s},{h}')",
        5_000,
    );
    let res = ctx_execute(req, &store, test_origin()).expect("probe must succeed");
    let payload = res.envelope.payload.data.as_ref().expect("inline payload");
    assert_eq!(payload.get("exit_code").and_then(Value::as_i64), Some(0));
    let stdout = payload.get("stdout").and_then(Value::as_str).unwrap_or("");
    let (soft_s, _hard_s) = stdout
        .lines()
        .next()
        .unwrap_or("")
        .split_once(',')
        .unwrap_or_else(|| panic!("expected 'soft,hard', got {stdout:?}"));
    let soft: u64 = soft_s
        .trim()
        .parse()
        .unwrap_or_else(|_| panic!("soft rlimit must parse, got {soft_s:?}"));
    assert_eq!(
        soft,
        256 * 1024 * 1024,
        "RLIMIT_AS soft must be 256 MiB (got {soft}); pre_exec cap not applied"
    );
}

/// F3: timeout must kill the entire process group. Before the fix the
/// descendant `sleep` keeps the stdout pipe open → drain thread stalls for
/// the natural `sleep` duration. With `kill(-pid, SIGKILL)` the group is
/// reaped and `ctx_execute` returns promptly.
#[cfg(unix)]
#[test]
fn test_ctx_execute_timeout_kills_process_group() {
    let store = InMemoryHandleStore::new();
    let tmp_path = format!("/tmp/openkb-bgpid-{}.txt", ulid::Ulid::new());
    // 30 s sleep → must be actively killed; can't exit naturally in-window.
    let script = format!("sleep 30 & echo $! > {}; wait", tmp_path);
    let req = req_raw(ScriptLang::Bash, &script, 300);

    let start = std::time::Instant::now();
    let result = ctx_execute(req, &store, test_origin());
    let elapsed = start.elapsed();

    assert!(
        matches!(result, Err(ExecuteError::Timeout { .. })),
        "expected Timeout, got {result:?}"
    );
    // Only returns promptly if the descendant was killed (releasing its
    // stdout pipe end). Without the fix drain waits ≈30 s for natural exit.
    assert!(
        elapsed < std::time::Duration::from_secs(5),
        "ctx_execute must return <5 s after timeout via process-group kill; took {elapsed:?}"
    );

    // Grace for bash to have flushed the pid before SIGKILL arrived.
    std::thread::sleep(std::time::Duration::from_millis(100));
    let bgpid_str =
        std::fs::read_to_string(&tmp_path).expect("bgpid file must exist after timeout");
    let bgpid: libc::pid_t = bgpid_str
        .trim()
        .parse()
        .unwrap_or_else(|_| panic!("bgpid must parse, got {bgpid_str:?}"));
    // kill(pid, 0): -1 w/ ESRCH → dead; 0 → alive.
    let rc = unsafe { libc::kill(bgpid, 0) };
    let _ = std::fs::remove_file(&tmp_path);
    assert_eq!(
        rc, -1,
        "bg sleep pid {bgpid} must be dead (libc::kill returned {rc}); pgroup not killed"
    );
}

/// R1 + R2: parent env must NOT leak into the sandboxed child, and PATH must
/// equal the sandbox allowlist (darwin-compatible — includes
/// `/opt/homebrew/bin`). Pre-fix, `Command::new("sh")` inherits the parent's
/// full environment; this test asserts a sentinel never appears in child
/// stdout and the canonical `SANDBOX_PATH` is exported.
#[cfg(unix)]
#[test]
#[serial_test::serial]
fn sandbox_does_not_inherit_arbitrary_parent_env() {
    // Sentinel chosen to be unmistakable + scoped to this test.
    const LEAK_KEY: &str = "SANDBOX_TEST_LEAK_VAR_R1R2";
    const LEAK_VAL: &str = "secret_should_not_appear_in_child";
    const EXPECTED_PATH: &str = "/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin";

    // RAII: removes LEAK_KEY on drop even if an assertion below panics.
    let _guard = EnvGuard::set(LEAK_KEY, LEAK_VAL);

    let store = InMemoryHandleStore::new();
    // `env` is at /usr/bin/env on darwin/linux — present via the allowlisted
    // PATH the implementation must inject.
    let req = req_raw(ScriptLang::Bash, "env", 5_000);
    let res = ctx_execute(req, &store, test_origin()).expect("sandbox env probe must succeed");

    // Resolve the captured stdout regardless of inline vs handle envelope.
    let stdout = match res.envelope.payload.mode {
        PayloadMode::Inline => res
            .envelope
            .payload
            .data
            .as_ref()
            .and_then(|v| v.get("stdout"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        PayloadMode::Handle => {
            let doc_id = res
                .envelope
                .payload
                .doc_id
                .as_ref()
                .expect("handle doc_id");
            let fetched = store.fetch(doc_id).expect("fetch ok").expect("resolvable");
            fetched
                .get("stdout")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string()
        }
    };

    assert!(
        !stdout.contains(LEAK_VAL),
        "parent env leaked into sandbox child (found {LEAK_VAL:?}); stdout:\n{stdout}"
    );
    assert!(
        !stdout.contains(LEAK_KEY),
        "parent env leaked into sandbox child (found {LEAK_KEY:?}); stdout:\n{stdout}"
    );
    let path_line = format!("PATH={EXPECTED_PATH}");
    assert!(
        stdout.lines().any(|l| l == path_line),
        "sandbox PATH not allowlisted; expected line {path_line:?}; stdout:\n{stdout}"
    );
}
