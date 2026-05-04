//! MVP `ctx_execute` handler contract tests (original P5b scope).
//!
//! Exercises:
//! * small-output runs return a valid inline envelope,
//! * large-output runs persist the payload to the [`HandleStore`] and return
//!   a handle envelope whose `doc_id` resolves back to the same value,
//! * exit codes and the two output streams are captured faithfully,
//! * the wall-clock timeout is enforced,
//! * the resulting envelope satisfies every v1 ABI invariant
//!   (`envelope::validate::validate`).

use serde_json::Value;

use super::{
    bash_req, ctx_execute, run, test_origin, validate, EnvelopeKind, ExecuteError, ExecuteRequest,
    HandleStore, InMemoryHandleStore, PayloadMode, ScriptLang, FAST_TIMEOUT_MS,
};

#[test]
fn test_ctx_execute_returns_inline_envelope_for_small_output() {
    let store = InMemoryHandleStore::new();
    let res = run(bash_req("echo hi"), &store);

    assert_eq!(res.envelope.payload.mode, PayloadMode::Inline);
    assert!(res.envelope.payload.data.is_some());
    assert!(res.envelope.payload.doc_id.is_none());

    let payload = res.envelope.payload.data.as_ref().unwrap();
    assert_eq!(payload.get("exit_code").and_then(Value::as_i64), Some(0));
    assert!(payload
        .get("stdout")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .contains("hi"));
}

#[test]
fn test_ctx_execute_returns_handle_envelope_for_large_output() {
    // `yes` alternates "y\n"; 5_000 bytes → JSON-escaped ≈ 10_000 bytes,
    // safely above the 4_096 inline threshold.
    let store = InMemoryHandleStore::new();
    let res = run(bash_req("yes | head -c 5000"), &store);

    assert_eq!(res.envelope.payload.mode, PayloadMode::Handle);
    let doc_id = res
        .envelope
        .payload
        .doc_id
        .as_ref()
        .expect("handle mode must carry a doc_id");
    assert!(doc_id.starts_with("sha256:"));
    assert!(res.envelope.payload.data.is_none());

    // HandleStore::fetch must resolve the doc_id back to the execute payload.
    let fetched = store
        .fetch(doc_id)
        .expect("store.fetch must not error")
        .expect("doc_id must be resolvable immediately after ctx_execute");
    assert!(fetched.get("stdout").is_some());
    assert!(fetched.get("exit_code").is_some());
    assert!(fetched.get("duration_ms").is_some());
}

#[test]
fn test_ctx_execute_captures_exit_code() {
    let store = InMemoryHandleStore::new();
    let res = run(bash_req("exit 7"), &store);
    let payload = res.envelope.payload.data.as_ref().expect("inline payload");
    assert_eq!(payload.get("exit_code").and_then(Value::as_i64), Some(7));
}

#[test]
fn test_ctx_execute_captures_stdout_and_stderr_separately() {
    let store = InMemoryHandleStore::new();
    let res = run(bash_req("echo out; echo err 1>&2"), &store);
    let payload = res.envelope.payload.data.as_ref().expect("inline payload");

    let stdout = payload.get("stdout").and_then(Value::as_str).unwrap_or("");
    let stderr = payload.get("stderr").and_then(Value::as_str).unwrap_or("");
    assert!(stdout.contains("out"), "stdout={stdout:?}");
    assert!(stderr.contains("err"), "stderr={stderr:?}");
    assert!(
        !stdout.contains("err"),
        "streams must not cross: {stdout:?}"
    );
    assert!(
        !stderr.contains("out"),
        "streams must not cross: {stderr:?}"
    );
}

#[test]
fn test_ctx_execute_enforces_timeout() {
    let store = InMemoryHandleStore::new();
    let req = ExecuteRequest {
        lang: ScriptLang::Bash,
        script: "sleep 2".to_string(),
        timeout_ms: Some(100),
    };
    let err = ctx_execute(req, &store, test_origin())
        .expect_err("sleeping past the timeout must return Timeout");
    match err {
        ExecuteError::Timeout { duration_ms } => {
            assert_eq!(duration_ms, 100);
        }
        other => panic!("expected Timeout, got {other:?}"),
    }
}

#[test]
fn test_ctx_execute_envelope_kind_is_res() {
    let store = InMemoryHandleStore::new();
    let res = run(bash_req("true"), &store);
    assert_eq!(res.envelope.kind, EnvelopeKind::Res);
}

#[test]
fn test_ctx_execute_envelope_intent_is_ctx_execute() {
    let store = InMemoryHandleStore::new();
    let res = run(bash_req("true"), &store);
    assert_eq!(res.envelope.intent, "ctx_execute");
}

#[test]
fn test_ctx_execute_envelope_validates_against_abi() {
    let store = InMemoryHandleStore::new();

    // Both inline and handle code paths must satisfy the v1 ABI.
    let inline_res = run(bash_req("echo hi"), &store);
    validate(&inline_res.envelope).expect("inline envelope must pass ABI validation");

    let handle_res = run(bash_req("yes | head -c 5000"), &store);
    validate(&handle_res.envelope).expect("handle envelope must pass ABI validation");
}

#[test]
fn test_ctx_execute_summary_under_120_chars() {
    let store = InMemoryHandleStore::new();
    let res = run(bash_req("echo hi"), &store);
    let summary = &res.envelope.payload.summary;
    assert!(!summary.is_empty(), "summary must be non-empty");
    assert!(
        summary.chars().count() <= 120,
        "summary length {} exceeds 120 chars: {summary:?}",
        summary.chars().count()
    );
    assert!(
        summary.starts_with("ctx_execute:"),
        "summary must label itself for the router: {summary:?}"
    );
}

#[test]
fn test_ctx_execute_rejects_empty_command() {
    let store = InMemoryHandleStore::new();
    for bad in ["", "   ", "\n\t "] {
        let req = ExecuteRequest {
            lang: ScriptLang::Bash,
            script: bad.to_string(),
            timeout_ms: Some(FAST_TIMEOUT_MS),
        };
        let err = ctx_execute(req, &store, test_origin())
            .expect_err(&format!("empty script {bad:?} must be rejected"));
        assert!(
            matches!(err, ExecuteError::InvalidRequest(_)),
            "expected InvalidRequest for {bad:?}, got {err:?}"
        );
    }
}
