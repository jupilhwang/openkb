//! `ctx_compress` — deterministic caveman summariser (Phase 6).
//!
//! Collapses an arbitrary JSON value into a short, bounded summary string
//! plus size/reduction metadata, all wrapped as a v1 response envelope.
//! The summariser is **not** an LLM — it walks the top level of `source`
//! deterministically so the output is reproducible and cheap to compute.

use super::types::{
    CompressError, CompressPayload, CompressRequest, DEFAULT_MAX_CHARS, MAX_SUMMARY_CHARS,
};
use crate::envelope::{wrap_res, Envelope, Origin, DEFAULT_INLINE_THRESHOLD};

/// MCP intent string emitted on the response envelope.
const INTENT: &str = "ctx_compress";

/// Hard cap for inline string previews inside [`caveman_digest`] before the
/// final summary truncation; keeps individual inline strings bounded even
/// when the global cap is raised.
const STRING_PREVIEW_CHARS: usize = 80;

/// Summarise `req.source` and return a wrapped response envelope.
///
/// Contract:
/// * `req.max_chars`, when supplied, is validated to `1..=MAX_SUMMARY_CHARS`
///   (the envelope ABI cap). `None` → [`DEFAULT_MAX_CHARS`].
/// * The produced `compressed_summary` is non-empty (envelope invariant) and
///   ≤ `max_chars` via `chars().take(...)` (Unicode-safe).
/// * `reduction_ratio` is clamped to `0.0..=1.0`; `0.0` when `source`
///   serializes to zero bytes.
pub fn ctx_compress(req: CompressRequest, origin: Origin) -> Result<Envelope, CompressError> {
    let max_chars = resolve_max_chars(req.max_chars)?;

    let original_bytes = serde_json::to_vec(&req.source)
        .map_err(|e| CompressError::InvalidRequest(format!("source serialize: {e}")))?;
    let original_size_bytes = original_bytes.len();

    let digest = caveman_digest(&req.source);
    let compressed_summary: String = digest.chars().take(max_chars).collect();
    let reduction_ratio = compute_ratio(compressed_summary.len(), original_size_bytes);

    let payload = CompressPayload {
        compressed_summary,
        original_size_bytes,
        reduction_ratio,
    };

    let env_summary = build_env_summary(&payload);
    let envelope = wrap_res(
        origin,
        INTENT,
        &payload,
        env_summary,
        DEFAULT_INLINE_THRESHOLD,
    )?;
    Ok(envelope)
}

/// Validate and resolve the caller-supplied cap.
fn resolve_max_chars(raw: Option<usize>) -> Result<usize, CompressError> {
    match raw {
        None => Ok(DEFAULT_MAX_CHARS),
        Some(0) => Err(CompressError::InvalidRequest(
            "max_chars must be ≥ 1".to_string(),
        )),
        Some(n) if n > MAX_SUMMARY_CHARS => Err(CompressError::InvalidRequest(format!(
            "max_chars must be ≤ {MAX_SUMMARY_CHARS}, got {n}"
        ))),
        Some(n) => Ok(n),
    }
}

/// Walk the top level of `value` and return a deterministic digest.
///
/// Dispatch:
/// * Object → `obj(k=N keys=a,b,c)` (up to 3 keys, lexicographic).
/// * Array  → `arr(n=N t=<type>)` where `t` is the type of the first element.
/// * String → truncated to [`STRING_PREVIEW_CHARS`] chars; ellipsis appended
///   when truncated.
/// * Number → its repr.
/// * Bool   → `true` / `false`.
/// * Null   → `null`.
fn caveman_digest(value: &serde_json::Value) -> String {
    use serde_json::Value;
    match value {
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            let preview: Vec<&str> = keys.iter().take(3).map(|s| s.as_str()).collect();
            if preview.is_empty() {
                format!("obj(k={})", map.len())
            } else {
                format!("obj(k={} keys={})", map.len(), preview.join(","))
            }
        }
        Value::Array(items) => {
            let ty = items.first().map(json_type_label).unwrap_or("empty");
            format!("arr(n={} t={})", items.len(), ty)
        }
        Value::String(s) => {
            if s.chars().count() > STRING_PREVIEW_CHARS {
                let head: String = s.chars().take(STRING_PREVIEW_CHARS).collect();
                format!("{head}…")
            } else {
                s.clone()
            }
        }
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Null => "null".to_string(),
    }
}

/// Short static label for each JSON value kind.
fn json_type_label(v: &serde_json::Value) -> &'static str {
    use serde_json::Value;
    match v {
        Value::Object(_) => "obj",
        Value::Array(_) => "arr",
        Value::String(_) => "str",
        Value::Number(_) => "num",
        Value::Bool(_) => "bool",
        Value::Null => "null",
    }
}

/// `compressed_bytes / original_bytes`, clamped to `0.0..=1.0`.
fn compute_ratio(compressed_bytes: usize, original_bytes: usize) -> f64 {
    if original_bytes == 0 {
        return 0.0;
    }
    let raw = compressed_bytes as f64 / original_bytes as f64;
    raw.clamp(0.0, 1.0)
}

/// Envelope-level summary (≤120 chars, Unicode-safe).
fn build_env_summary(p: &CompressPayload) -> String {
    let raw = format!(
        "ctx_compress: orig={}B sum={}c ratio={:.2}",
        p.original_size_bytes,
        p.compressed_summary.chars().count(),
        p.reduction_ratio
    );
    raw.chars().take(MAX_SUMMARY_CHARS).collect()
}
