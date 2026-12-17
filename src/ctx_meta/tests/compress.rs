//! `ctx_compress` tests (Phase 6).
//!
//! Exercises:
//! * basic res-envelope shape + caveman summary presence,
//! * summary stays within the envelope ABI 120-char cap,
//! * `reduction_ratio` stays within `0.0..=1.0`,
//! * the wrapped envelope passes the v1 ABI validator,
//! * `max_chars` above the ABI ceiling is rejected.

use serde_json::json;

use super::{
    ctx_compress, test_origin, unwrap_data, validate, CompressError, CompressPayload,
    CompressRequest, EnvelopeKind,
};

fn req_with(source: serde_json::Value, max_chars: Option<usize>) -> CompressRequest {
    CompressRequest { source, max_chars }
}

#[test]
fn test_compress_returns_res_envelope_with_summary() {
    let source = json!({
        "task": "Phase 6 ctx_meta",
        "branch": "feature/openkb-context-mode-v1",
        "notes": "big payload body",
    });
    let env = ctx_compress(req_with(source, None), test_origin())
        .expect("ctx_compress must succeed for a well-formed JSON object");

    assert_eq!(env.kind, EnvelopeKind::Res);
    assert_eq!(env.intent, "ctx_compress");
    assert!(
        !env.payload.summary.is_empty(),
        "envelope summary must be non-empty"
    );
    let payload: CompressPayload = unwrap_data(&env)
        .expect("payload deserializes")
        .expect("inline data present");
    assert!(
        !payload.compressed_summary.is_empty(),
        "compressed_summary must be non-empty"
    );
    assert!(
        payload.compressed_summary.contains("obj"),
        "summary should reflect object shape: {:?}",
        payload.compressed_summary
    );
}

#[test]
fn test_compress_summary_under_120_chars() {
    // Produce something with a huge string value so the default summary
    // would overflow without the `.chars().take(max)` guard.
    let big_string = "a".repeat(10_000);
    let source = json!({ "oversized": big_string });
    let env = ctx_compress(req_with(source, None), test_origin())
        .expect("ctx_compress must succeed on large object payload");

    let env_chars = env.payload.summary.chars().count();
    assert!(
        env_chars <= 120,
        "envelope summary {env_chars} chars > 120: {:?}",
        env.payload.summary
    );

    let payload: CompressPayload = unwrap_data(&env)
        .expect("payload deserializes")
        .expect("inline data present");
    let inner_chars = payload.compressed_summary.chars().count();
    assert!(
        inner_chars <= 120,
        "compressed_summary {inner_chars} chars > 120: {:?}",
        payload.compressed_summary
    );

    // Validator enforces the ABI contract end-to-end.
    validate(&env).expect("envelope must pass v1 ABI validation");
}

#[test]
fn test_compress_reduction_ratio_between_0_and_1() {
    // Small payload: a tiny string.
    let small = json!("x");
    let env_small = ctx_compress(req_with(small, None), test_origin()).expect("small ok");
    let p_small: CompressPayload = unwrap_data(&env_small).unwrap().unwrap();
    assert!(
        (0.0..=1.0).contains(&p_small.reduction_ratio),
        "ratio {} not in 0..=1 (small)",
        p_small.reduction_ratio
    );

    // Big payload: a fat array. Reduction ratio should be < 1 (compressed is
    // much smaller than the serialized source).
    let big = json!((0..2000).map(|i| i.to_string()).collect::<Vec<_>>());
    let env_big = ctx_compress(req_with(big, None), test_origin()).expect("big ok");
    let p_big: CompressPayload = unwrap_data(&env_big).unwrap().unwrap();
    assert!(
        (0.0..=1.0).contains(&p_big.reduction_ratio),
        "ratio {} not in 0..=1 (big)",
        p_big.reduction_ratio
    );
    assert!(
        p_big.reduction_ratio < 1.0,
        "expected compression: ratio={}",
        p_big.reduction_ratio
    );
    assert!(p_big.original_size_bytes > p_big.compressed_summary.len());
}

#[test]
fn test_compress_rejects_oversized_max_chars() {
    let err = ctx_compress(req_with(json!({"x": 1}), Some(121)), test_origin())
        .expect_err("max_chars > 120 must be rejected");
    assert!(
        matches!(err, CompressError::InvalidRequest(_)),
        "expected InvalidRequest, got {err:?}"
    );
}
