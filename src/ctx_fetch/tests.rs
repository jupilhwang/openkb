//! TDD suite for the `ctx_fetch` MVP handler (Phase 5a).
//!
//! Exercises the handler contract:
//! * handle resolution returns a v1 `Res` envelope with the stored payload,
//! * missing handles produce `FetchError::NotFound`,
//! * malformed handles produce `FetchError::InvalidDocId`,
//! * the resulting envelope satisfies `envelope::validate::validate()`.

use serde_json::json;

use super::{ctx_fetch, FetchError, FetchRequest, HandleStore, InMemoryHandleStore};
use crate::envelope::{validate, EnvelopeKind, PayloadMode};

// --- fixtures -------------------------------------------------------------

/// A syntactically valid sha256 handle (64 lowercase hex chars). The digest
/// value itself is opaque to the MVP handler; only the shape matters.
const VALID_DOC_ID: &str =
    "sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

const MISSING_DOC_ID: &str =
    "sha256:fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210";

fn seeded_store() -> InMemoryHandleStore {
    let store = InMemoryHandleStore::new();
    store
        .insert(VALID_DOC_ID, json!({"answer": 42}))
        .expect("seed insert");
    store
}

// --- RED tests ------------------------------------------------------------

#[test]
fn test_ctx_fetch_returns_envelope_when_found() {
    let store = seeded_store();
    let req = FetchRequest {
        doc_id: VALID_DOC_ID.to_string(),
    };
    let res = ctx_fetch(req, &store).expect("expected Ok(..) for a stored handle");
    assert_eq!(res.envelope.payload.data, Some(json!({"answer": 42})));
}

#[test]
fn test_ctx_fetch_returns_not_found_when_missing() {
    let store = seeded_store();
    let req = FetchRequest {
        doc_id: MISSING_DOC_ID.to_string(),
    };
    let err = ctx_fetch(req, &store).expect_err("missing handle must error");
    assert!(
        matches!(err, FetchError::NotFound(ref id) if id == MISSING_DOC_ID),
        "unexpected error variant: {err:?}"
    );
}

#[test]
fn test_ctx_fetch_rejects_invalid_doc_id_format() {
    let store = seeded_store();
    let bad_inputs = [
        "not-a-handle",                                                            // no prefix
        "sha256:",                                                                 // prefix only
        "md5:abcdef",  // wrong algorithm
        "sha256:XYZ",  // uppercase / non-hex
        "sha256:0123", // too short
        "sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdeG", // non-hex char
    ];
    for bad in bad_inputs {
        let req = FetchRequest {
            doc_id: bad.to_string(),
        };
        let err =
            ctx_fetch(req, &store).expect_err(&format!("expected InvalidDocId error for {bad:?}"));
        assert!(
            matches!(err, FetchError::InvalidDocId(ref got) if got == bad),
            "case {bad:?}: unexpected error {err:?}"
        );
    }
}

#[test]
fn test_ctx_fetch_envelope_kind_is_res() {
    let store = seeded_store();
    let req = FetchRequest {
        doc_id: VALID_DOC_ID.to_string(),
    };
    let res = ctx_fetch(req, &store).expect("ok");
    assert_eq!(res.envelope.kind, EnvelopeKind::Res);
}

#[test]
fn test_ctx_fetch_envelope_intent_is_ctx_fetch() {
    let store = seeded_store();
    let req = FetchRequest {
        doc_id: VALID_DOC_ID.to_string(),
    };
    let res = ctx_fetch(req, &store).expect("ok");
    assert_eq!(res.envelope.intent, "ctx_fetch");
}

#[test]
fn test_ctx_fetch_envelope_validates_against_abi() {
    let store = seeded_store();
    let req = FetchRequest {
        doc_id: VALID_DOC_ID.to_string(),
    };
    let res = ctx_fetch(req, &store).expect("ok");
    validate(&res.envelope).expect("envelope must satisfy v1 ABI invariants");
}

#[test]
fn test_ctx_fetch_inline_mode_enforced() {
    let store = seeded_store();
    let req = FetchRequest {
        doc_id: VALID_DOC_ID.to_string(),
    };
    let res = ctx_fetch(req, &store).expect("ok");
    assert_eq!(res.envelope.payload.mode, PayloadMode::Inline);
    assert!(res.envelope.payload.data.is_some());
    assert!(res.envelope.payload.doc_id.is_none());
}

#[test]
fn test_ctx_fetch_summary_under_120_chars() {
    let store = seeded_store();
    let req = FetchRequest {
        doc_id: VALID_DOC_ID.to_string(),
    };
    let res = ctx_fetch(req, &store).expect("ok");
    let summary = &res.envelope.payload.summary;
    assert!(!summary.is_empty(), "summary must be non-empty");
    assert!(
        summary.chars().count() <= 120,
        "summary length {} exceeds 120 chars",
        summary.chars().count()
    );
    // Spec: "ctx_fetch: <doc_id truncated to first 16 chars>".
    assert!(
        summary.starts_with("ctx_fetch: "),
        "summary must start with the ctx_fetch label, got {summary:?}"
    );
    let first_16: String = VALID_DOC_ID.chars().take(16).collect();
    assert!(
        summary.contains(&first_16),
        "summary must include first 16 chars of doc_id, got {summary:?}"
    );
}

// --- HandleStore fixture behavior ----------------------------------------

#[test]
fn test_in_memory_handle_store_roundtrip() {
    let store = InMemoryHandleStore::new();
    assert!(store.fetch(VALID_DOC_ID).expect("ok").is_none());
    store
        .insert(VALID_DOC_ID, json!([1, 2, 3]))
        .expect("insert");
    assert_eq!(
        store.fetch(VALID_DOC_ID).expect("ok"),
        Some(json!([1, 2, 3]))
    );
}

#[test]
fn test_ctx_fetch_forces_inline_for_large_payload() {
    // Build a ~8 KiB JSON value — well over the 4 KiB default inline threshold.
    // `wrap_res` with the default threshold would flip this to handle mode;
    // `ctx_fetch` MUST force inline regardless, because materializing a handle
    // into *another* handle would be a no-op loop defeating the purpose.
    let blob: String = "a".repeat(8 * 1024);
    let payload = json!({ "blob": blob });
    let serialized_size = serde_json::to_vec(&payload).expect("serialize").len();
    assert!(
        serialized_size > crate::envelope::DEFAULT_INLINE_THRESHOLD,
        "fixture must exceed default inline threshold, got {serialized_size} bytes"
    );

    let store = InMemoryHandleStore::new();
    store.insert(VALID_DOC_ID, payload.clone()).expect("insert");

    let req = FetchRequest {
        doc_id: VALID_DOC_ID.to_string(),
    };
    let res = ctx_fetch(req, &store).expect("ok");
    assert_eq!(
        res.envelope.payload.mode,
        PayloadMode::Inline,
        "ctx_fetch must force inline even when payload > threshold"
    );
    assert!(
        res.envelope.payload.data.is_some(),
        "inline envelope must carry data"
    );
    assert_eq!(res.envelope.payload.data.as_ref(), Some(&payload));
    assert!(
        res.envelope.payload.doc_id.is_none(),
        "forced-inline envelope must NOT carry a doc_id handle"
    );
    validate(&res.envelope).expect("forced-inline envelope must remain ABI-valid");
}
