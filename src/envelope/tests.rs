//! Unit tests for the Envelope v1 ABI.
//!
//! These tests drive the TDD cycle for Phase 0: types, serde roundtrip,
//! validation invariants, wrap/unwrap helpers, and size-threshold routing.

use super::*;
use chrono::{DateTime, Utc};
use serde_json::json;

// --- test fixtures --------------------------------------------------------

const VALID_ULID_A: &str = "01ARZ3NDEKTSV4RRFFQ69G5FAV";
const VALID_ULID_B: &str = "01ARZ3NDEKTSV4RRFFQ69G5FAW";
const VALID_ULID_C: &str = "01ARZ3NDEKTSV4RRFFQ69G5FAX";

fn sample_ts() -> DateTime<Utc> {
    DateTime::parse_from_rfc3339("2026-05-03T21:30:00Z")
        .unwrap()
        .with_timezone(&Utc)
}

fn sample_origin() -> Origin {
    Origin {
        tool: "openkb".to_string(),
        agent: "dev".to_string(),
        project: Some("openkb-context-mode".to_string()),
    }
}

fn minimal_inline_envelope(kind: EnvelopeKind) -> Envelope {
    Envelope {
        v: "1".to_string(),
        kind,
        id: VALID_ULID_A.to_string(),
        session: VALID_ULID_B.to_string(),
        parent_id: None,
        ts: sample_ts(),
        origin: sample_origin(),
        intent: "test.intent".to_string(),
        payload: Payload {
            mode: PayloadMode::Inline,
            summary: "caveman summary".to_string(),
            data: Some(json!({"k": "v"})),
            doc_id: None,
            size_bytes: 10,
            truncated: false,
        },
        refs: vec![],
        tags: vec![],
        error: None,
        ctx_hint: None,
    }
}

fn minimal_handle_envelope() -> Envelope {
    Envelope {
        v: "1".to_string(),
        kind: EnvelopeKind::Res,
        id: VALID_ULID_A.to_string(),
        session: VALID_ULID_B.to_string(),
        parent_id: Some(VALID_ULID_C.to_string()),
        ts: sample_ts(),
        origin: sample_origin(),
        intent: "test.intent".to_string(),
        payload: Payload {
            mode: PayloadMode::Handle,
            summary: "big blob".to_string(),
            data: None,
            doc_id: Some("sha256:deadbeef".to_string()),
            size_bytes: 10_000,
            truncated: false,
        },
        refs: vec![],
        tags: vec![],
        error: None,
        ctx_hint: None,
    }
}

// --- T6.1 / T6.2 / T6.3 — serde roundtrips --------------------------------

#[test]
fn test_envelope_serde_roundtrip_req() {
    let env = minimal_inline_envelope(EnvelopeKind::Req);
    let json = serde_json::to_string(&env).expect("serialize");
    let back: Envelope = serde_json::from_str(&json).expect("deserialize");
    assert_eq!(env, back);
}

#[test]
fn test_envelope_serde_roundtrip_res() {
    let env = minimal_inline_envelope(EnvelopeKind::Res);
    let json = serde_json::to_string(&env).expect("serialize");
    let back: Envelope = serde_json::from_str(&json).expect("deserialize");
    assert_eq!(env, back);
}

#[test]
fn test_envelope_serde_roundtrip_evt() {
    let env = minimal_inline_envelope(EnvelopeKind::Evt);
    let json = serde_json::to_string(&env).expect("serialize");
    let back: Envelope = serde_json::from_str(&json).expect("deserialize");
    assert_eq!(env, back);
}

// --- T6.4 / T6.5 — validation passes --------------------------------------

#[test]
fn test_validate_ok_inline() {
    let env = minimal_inline_envelope(EnvelopeKind::Req);
    assert!(
        validate(&env).is_ok(),
        "expected inline envelope to validate"
    );
}

#[test]
fn test_validate_ok_handle() {
    let env = minimal_handle_envelope();
    assert!(
        validate(&env).is_ok(),
        "expected handle envelope to validate"
    );
}

// --- T6.6 / T6.7 / T6.8 — summary / version invariants --------------------

#[test]
fn test_validate_fails_empty_summary() {
    let mut env = minimal_inline_envelope(EnvelopeKind::Req);
    env.payload.summary = String::new();
    let errs = validate(&env).expect_err("empty summary must fail");
    assert!(errs
        .iter()
        .any(|e| matches!(e, ValidationError::SummaryEmpty)));
}

#[test]
fn test_validate_fails_summary_too_long() {
    let mut env = minimal_inline_envelope(EnvelopeKind::Req);
    env.payload.summary = "x".repeat(121);
    let errs = validate(&env).expect_err("121-char summary must fail");
    assert!(errs
        .iter()
        .any(|e| matches!(e, ValidationError::SummaryTooLong { .. })));
}

#[test]
fn test_validate_fails_wrong_version() {
    let mut env = minimal_inline_envelope(EnvelopeKind::Req);
    env.v = "2".to_string();
    let errs = validate(&env).expect_err("wrong version must fail");
    assert!(errs
        .iter()
        .any(|e| matches!(e, ValidationError::WrongVersion { .. })));
}

// --- T6.9 / T6.10 / T6.11 — XOR invariants --------------------------------

#[test]
fn test_validate_fails_both_data_and_doc_id() {
    let mut env = minimal_inline_envelope(EnvelopeKind::Req);
    env.payload.doc_id = Some("sha256:abc".to_string());
    let errs = validate(&env).expect_err("both data and doc_id must fail");
    assert!(errs
        .iter()
        .any(|e| matches!(e, ValidationError::PayloadBoth)));
}

#[test]
fn test_validate_fails_neither_data_nor_doc_id() {
    let mut env = minimal_inline_envelope(EnvelopeKind::Req);
    env.payload.data = None;
    env.payload.doc_id = None;
    let errs = validate(&env).expect_err("neither data nor doc_id must fail");
    assert!(errs
        .iter()
        .any(|e| matches!(e, ValidationError::PayloadNeither)));
}

#[test]
fn test_validate_fails_mode_data_mismatch() {
    let mut env = minimal_inline_envelope(EnvelopeKind::Req);
    env.payload.mode = PayloadMode::Handle;
    // data still set, doc_id still None → mode/shape mismatch
    let errs = validate(&env).expect_err("mode=handle with data must fail");
    assert!(errs
        .iter()
        .any(|e| matches!(e, ValidationError::ModeShapeMismatch { .. })));
}

#[test]
fn test_validate_fails_mode_inline_with_doc_id() {
    // Inverse of `test_validate_fails_mode_data_mismatch`: mode=inline but
    // only doc_id set (no data). Complements existing both/neither XOR tests.
    let mut env = minimal_inline_envelope(EnvelopeKind::Req);
    env.payload.mode = PayloadMode::Inline;
    env.payload.data = None;
    env.payload.doc_id = Some("sha256:abc".to_string());
    let errs = validate(&env).expect_err("mode=inline with doc_id must fail");
    assert!(errs
        .iter()
        .any(|e| matches!(e, ValidationError::ModeShapeMismatch { .. })));
}

// --- T6.12 — ULID shape ---------------------------------------------------

#[test]
fn test_validate_invalid_ulid() {
    let mut env = minimal_inline_envelope(EnvelopeKind::Req);
    env.id = "not-a-ulid".to_string();
    let errs = validate(&env).expect_err("non-ULID id must fail");
    assert!(errs
        .iter()
        .any(|e| matches!(e, ValidationError::InvalidUlid { .. })));
}

// --- ULID adversarial boundaries (Phase 0 refactor) ----------------------

/// Table-driven sweep of bad ULIDs that must all be rejected.
#[test]
fn test_validate_fails_ulid_boundaries() {
    let cases = [
        ("empty", ""),
        ("too_short_25", "01ARZ3NDEKTSV4RRFFQ69G5FA"),
        ("too_long_27", "01ARZ3NDEKTSV4RRFFQ69G5FAVX"),
        ("invalid_alphabet_I", "01ARZ3NDEKTSV4RRFFQ69G5FAI"),
    ];
    for (name, bad) in cases {
        let mut env = minimal_inline_envelope(EnvelopeKind::Req);
        env.id = bad.to_string();
        let errs = validate(&env)
            .unwrap_err_or_else_panic(&format!("case {name}: id={bad:?} must be rejected"));
        assert!(
            errs.iter()
                .any(|e| matches!(e, ValidationError::InvalidUlid { field: "id", .. })),
            "case {name}: expected InvalidUlid for id, got {errs:?}"
        );
    }
}

/// ULIDs must be strictly uppercase — the schema's regex is
/// `^[0-9A-HJKMNP-TV-Z]{26}$` so the Rust validator must not relax it.
#[test]
fn test_validate_fails_ulid_lowercase() {
    let mut env = minimal_inline_envelope(EnvelopeKind::Req);
    env.id = "01arz3ndektsv4rrffq69g5fav".to_string();
    let errs =
        validate(&env).expect_err("lowercase ULID must be rejected (schema is uppercase-only)");
    assert!(
        errs.iter()
            .any(|e| matches!(e, ValidationError::InvalidUlid { field: "id", .. })),
        "expected InvalidUlid for lowercase id, got {errs:?}"
    );
}

// Small helper to give table-driven test rows a clearer panic message.
trait UnwrapErrOrPanic<T, E> {
    fn unwrap_err_or_else_panic(self, msg: &str) -> E;
}
impl<T, E> UnwrapErrOrPanic<T, E> for Result<T, E> {
    fn unwrap_err_or_else_panic(self, msg: &str) -> E {
        match self {
            Ok(_) => panic!("{msg}"),
            Err(e) => e,
        }
    }
}

// --- T6.13 / T6.14 — wrap_req -------------------------------------------

#[test]
fn test_wrap_req_inline_under_threshold() {
    let env = wrap_req(
        sample_origin(),
        "ping",
        json!({"n": 1}),
        DEFAULT_INLINE_THRESHOLD,
    )
    .expect("wrap_req");
    assert_eq!(env.v, "1");
    assert_eq!(env.kind, EnvelopeKind::Req);
    assert_eq!(env.payload.mode, PayloadMode::Inline);
    assert!(env.payload.data.is_some());
    assert!(env.payload.doc_id.is_none());
    assert!(!env.payload.summary.is_empty());
    assert!(validate(&env).is_ok());
}

#[test]
fn test_wrap_req_handle_over_threshold() {
    // Build > 4KB payload.
    let big = json!({ "blob": "x".repeat(5000) });
    let env = wrap_req(sample_origin(), "upload", big, DEFAULT_INLINE_THRESHOLD).expect("wrap_req");
    assert_eq!(env.payload.mode, PayloadMode::Handle);
    assert!(env.payload.data.is_none());
    let doc_id = env.payload.doc_id.as_ref().expect("doc_id");
    assert!(
        doc_id.starts_with("sha256:"),
        "doc_id should be sha256: prefixed, got {doc_id}"
    );
    assert!(validate(&env).is_ok());
}

// --- T6.15 — summary preservation ----------------------------------------

#[test]
fn test_wrap_res_summary_preserved() {
    let env = wrap_res(
        sample_origin(),
        "reply",
        json!({"ok": true}),
        "caveman says yes".to_string(),
        DEFAULT_INLINE_THRESHOLD,
    )
    .expect("wrap_res");
    assert_eq!(env.kind, EnvelopeKind::Res);
    assert_eq!(env.payload.summary, "caveman says yes");
    assert!(validate(&env).is_ok());
}

// --- T6.16 / T6.17 — unwrap -----------------------------------------------

#[test]
fn test_unwrap_inline_returns_data() {
    let env = wrap_req(
        sample_origin(),
        "ping",
        json!({"n": 42}),
        DEFAULT_INLINE_THRESHOLD,
    )
    .expect("wrap_req");
    let got: Option<serde_json::Value> = unwrap_data(&env).expect("unwrap");
    assert_eq!(got, Some(json!({"n": 42})));
}

#[test]
fn test_unwrap_handle_returns_none() {
    let env = wrap_req(
        sample_origin(),
        "upload",
        json!({ "blob": "x".repeat(5000) }),
        DEFAULT_INLINE_THRESHOLD,
    )
    .expect("wrap_req");
    let got: Option<serde_json::Value> = unwrap_data(&env).expect("unwrap");
    assert_eq!(got, None);
}

// --- T6.18 — threshold boundary ------------------------------------------

#[test]
fn test_threshold_boundary() {
    // Construct a JSON whose serialized length is exactly DEFAULT_INLINE_THRESHOLD (4096).
    // Shape: {"s":"<padding>"}  =  7 overhead + padding
    let overhead = r#"{"s":""}"#.len();
    let inline_len = DEFAULT_INLINE_THRESHOLD - overhead; // → inline (==threshold)
    let inline_payload = json!({ "s": "x".repeat(inline_len) });
    let inline_env = wrap_req(
        sample_origin(),
        "at-boundary",
        inline_payload.clone(),
        DEFAULT_INLINE_THRESHOLD,
    )
    .expect("wrap_req inline");
    assert_eq!(
        serde_json::to_vec(&inline_payload).unwrap().len(),
        DEFAULT_INLINE_THRESHOLD,
        "fixture must be exactly threshold bytes"
    );
    assert_eq!(
        inline_env.payload.mode,
        PayloadMode::Inline,
        "size == threshold must stay inline"
    );

    // One byte over the threshold → handle.
    let over_payload = json!({ "s": "x".repeat(inline_len + 1) });
    let over_env = wrap_req(
        sample_origin(),
        "over-boundary",
        over_payload,
        DEFAULT_INLINE_THRESHOLD,
    )
    .expect("wrap_req handle");
    assert_eq!(
        over_env.payload.mode,
        PayloadMode::Handle,
        "size > threshold must switch to handle"
    );
}

// --- summary boundary (unicode-aware, Phase 0 refactor) -----------------

#[test]
fn test_validate_ok_summary_120_chars_ascii() {
    let mut env = minimal_inline_envelope(EnvelopeKind::Req);
    env.payload.summary = "a".repeat(120);
    assert!(
        validate(&env).is_ok(),
        "exactly 120 ASCII chars must pass (boundary)"
    );
}

#[test]
fn test_validate_ok_summary_120_chars_multibyte() {
    let mut env = minimal_inline_envelope(EnvelopeKind::Req);
    env.payload.summary = "한".repeat(120); // 120 chars, 360 bytes
    assert!(
        validate(&env).is_ok(),
        "120 multibyte chars must pass (proves .chars().count(), not .len())"
    );
}

#[test]
fn test_validate_fails_summary_121_chars_multibyte() {
    let mut env = minimal_inline_envelope(EnvelopeKind::Req);
    env.payload.summary = "한".repeat(121); // 121 chars, 363 bytes
    let errs = validate(&env).expect_err("121 multibyte chars must fail");
    assert!(errs
        .iter()
        .any(|e| matches!(e, ValidationError::SummaryTooLong { .. })));
}

// --- deny_unknown_fields — ABI tightening (Phase 0 refactor) -------------

#[test]
fn test_origin_rejects_unknown_fields() {
    let raw = json!({
        "tool": "openkb",
        "agent": "dev",
        "project": "openkb-context-mode",
        "extra_field": "x"
    });
    let result: Result<Origin, _> = serde_json::from_value(raw);
    assert!(
        result.is_err(),
        "Origin must reject unknown fields (ABI contract)"
    );
}

#[test]
fn test_envelope_rejects_unknown_fields() {
    let env = minimal_inline_envelope(EnvelopeKind::Req);
    let mut raw = serde_json::to_value(&env).expect("serialize");
    raw.as_object_mut()
        .unwrap()
        .insert("extra_field".to_string(), json!("x"));
    let result: Result<Envelope, _> = serde_json::from_value(raw);
    assert!(
        result.is_err(),
        "Envelope must reject unknown top-level fields (ABI contract)"
    );
}

// --- F7 — cross-language null deserialization (G2 iteration 2) ------------

/// TS-emitted wire JSON contains `"data": null` when the caller passes
/// `opts.data === undefined` (normalized to `null` at plugin/envelope.ts:49).
/// The Rust `Payload.data` field must deserialize that JSON `null` into
/// `Some(Value::Null)` — *not* `None` — so the XOR validator sees a present
/// payload and does not reject with `PayloadNeither`.
#[test]
fn test_deserialize_payload_data_null_is_present() {
    let json = r#"{"v":"1","kind":"req","id":"01JHQX2KZM7T3Y4N5P6Q7R8S9T","session":"01JHQX2KZM7T3Y4N5P6Q7R8S9T","ts":"2026-05-03T12:00:00Z","origin":{"tool":"t","agent":"a"},"intent":"x","payload":{"mode":"inline","summary":"s","size_bytes":4,"data":null},"refs":[],"tags":[]}"#;
    let env: Envelope = serde_json::from_str(json).expect("deserialize null-data envelope");
    assert_eq!(
        env.payload.data,
        Some(serde_json::Value::Null),
        "JSON `data: null` must deserialize as Some(Value::Null), not None"
    );
    assert_eq!(env.payload.doc_id, None, "doc_id absent stays None");
    super::validate::validate(&env)
        .expect("validator must accept explicit null data (XOR satisfied)");
}

/// Absence of `data` (field omitted entirely) must still yield `None` so the
/// XOR validator rejects with `PayloadNeither`. This pins the serde contract
/// that `#[serde(default, deserialize_with = ...)]` only invokes the custom
/// deserializer when the JSON field is present.
#[test]
fn test_deserialize_payload_data_absent_is_none() {
    let json = r#"{"v":"1","kind":"req","id":"01JHQX2KZM7T3Y4N5P6Q7R8S9T","session":"01JHQX2KZM7T3Y4N5P6Q7R8S9T","ts":"2026-05-03T12:00:00Z","origin":{"tool":"t","agent":"a"},"intent":"x","payload":{"mode":"inline","summary":"s","size_bytes":4},"refs":[],"tags":[]}"#;
    let env: Envelope = serde_json::from_str(json).expect("deserialize absent-data envelope");
    assert_eq!(env.payload.data, None, "absent data field must stay None");
    let errs = super::validate::validate(&env)
        .expect_err("absent data + absent doc_id must fail XOR validation");
    assert!(
        errs.iter()
            .any(|e| matches!(e, ValidationError::PayloadNeither)),
        "expected PayloadNeither, got {errs:?}"
    );
}

// --- T7 — schema ↔ Rust consistency --------------------------------------

#[test]
fn test_rust_envelope_matches_json_schema() {
    let schema_str = include_str!("../../schemas/envelope.v1.json");
    let schema_json: serde_json::Value = serde_json::from_str(schema_str).expect("schema JSON");
    let compiled = jsonschema::JSONSchema::options()
        .with_draft(jsonschema::Draft::Draft202012)
        .compile(&schema_json)
        .expect("compile schema");

    // Inline envelope should pass.
    let inline = minimal_inline_envelope(EnvelopeKind::Req);
    let inline_json = serde_json::to_value(&inline).expect("serialize");
    let result = compiled.validate(&inline_json);
    if let Err(errors) = result {
        let msgs: Vec<String> = errors.map(|e| e.to_string()).collect();
        panic!("inline envelope failed schema: {msgs:?}\nJSON: {inline_json}");
    }

    // Handle envelope should pass.
    let handle = minimal_handle_envelope();
    let handle_json = serde_json::to_value(&handle).expect("serialize");
    let result = compiled.validate(&handle_json);
    if let Err(errors) = result {
        let msgs: Vec<String> = errors.map(|e| e.to_string()).collect();
        panic!("handle envelope failed schema: {msgs:?}\nJSON: {handle_json}");
    }
}
