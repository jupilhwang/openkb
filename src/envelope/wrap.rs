//! Builders that turn typed Rust data into a validated v1 `Envelope`.
//!
//! The wrap helpers decide between inline and handle mode based on the
//! serialized byte size of the payload, and always run the result through
//! [`super::validate::validate`] so the caller gets a guaranteed-valid
//! envelope (or a precise `EnvelopeError::Invalid` listing every violation).
//!
//! # Handle format
//!
//! `"sha256:" + hex(sha256(serde_json::to_vec(&data)))`
//!
//! **NOTE:** This hashes the *serialized* bytes as produced by
//! `serde_json::to_vec`. Two semantically equivalent `data` values may produce
//! different handles if their serialization differs (e.g., `HashMap` key order,
//! whitespace, float representation). Canonical-JSON hashing (stable key order,
//! no whitespace) is deferred to Phase 5a (handle store). For Phase 0,
//! `wrap_*` callers must ensure they pass a stable serialization if handle
//! stability matters.

use chrono::Utc;
use serde::Serialize;
use sha2::{Digest, Sha256};
use ulid::Ulid;

use super::types::{Envelope, EnvelopeError, EnvelopeKind, Origin, Payload, PayloadMode};
use super::validate::validate;

/// Default inline/handle threshold: 4 KiB.
///
/// Payloads whose serialized JSON length is `<=` this boundary are carried
/// inline; larger payloads switch to handle mode (sha256 content address).
pub const DEFAULT_INLINE_THRESHOLD: usize = 4096;

/// Build a request envelope. Summary is auto-derived from `intent`.
pub fn wrap_req<T: Serialize>(
    origin: Origin,
    intent: &str,
    data: T,
    threshold_bytes: usize,
) -> Result<Envelope, EnvelopeError> {
    let summary = caveman_summary(intent);
    wrap_internal(
        EnvelopeKind::Req,
        origin,
        intent,
        data,
        summary,
        threshold_bytes,
    )
}

/// Build a response envelope; caller supplies the caveman summary.
pub fn wrap_res<T: Serialize>(
    origin: Origin,
    intent: &str,
    data: T,
    summary: String,
    threshold_bytes: usize,
) -> Result<Envelope, EnvelopeError> {
    wrap_internal(
        EnvelopeKind::Res,
        origin,
        intent,
        data,
        summary,
        threshold_bytes,
    )
}

/// Build a response envelope that is **always** inline, regardless of payload size.
///
/// The inline/handle threshold exists to keep huge blobs out of the envelope
/// stream. A few call sites — notably `ctx_fetch` — cannot honour that
/// tradeoff: their whole purpose is to materialise a stored handle into its
/// concrete contents. Wrapping the result as another handle would be a
/// no-op loop.
///
/// Implementation note: this is a thin wrapper over [`wrap_res`] with the
/// threshold clamped to `usize::MAX`. It does not alter the envelope ABI —
/// the resulting envelope still passes [`super::validate::validate`] and is
/// indistinguishable from any other inline response.
pub fn wrap_res_inline_forced<T: Serialize>(
    origin: Origin,
    intent: &str,
    data: T,
    summary: String,
) -> Result<Envelope, EnvelopeError> {
    wrap_res(origin, intent, data, summary, usize::MAX)
}

/// Build an event envelope; caller supplies the caveman summary.
pub fn wrap_evt<T: Serialize>(
    origin: Origin,
    intent: &str,
    data: T,
    summary: String,
    threshold_bytes: usize,
) -> Result<Envelope, EnvelopeError> {
    wrap_internal(
        EnvelopeKind::Evt,
        origin,
        intent,
        data,
        summary,
        threshold_bytes,
    )
}

fn wrap_internal<T: Serialize>(
    kind: EnvelopeKind,
    origin: Origin,
    intent: &str,
    data: T,
    summary: String,
    threshold_bytes: usize,
) -> Result<Envelope, EnvelopeError> {
    let bytes = serde_json::to_vec(&data)?;
    let size_bytes = bytes.len();
    let payload = build_payload(bytes, size_bytes, summary, threshold_bytes);

    let env = Envelope {
        v: "1".to_string(),
        kind,
        id: Ulid::new().to_string(),
        session: Ulid::new().to_string(),
        parent_id: None,
        ts: Utc::now(),
        origin,
        intent: intent.to_string(),
        payload,
        refs: Vec::new(),
        tags: Vec::new(),
        error: None,
        ctx_hint: None,
    };

    validate(&env).map_err(EnvelopeError::Invalid)?;
    Ok(env)
}

fn build_payload(
    bytes: Vec<u8>,
    size_bytes: usize,
    summary: String,
    threshold_bytes: usize,
) -> Payload {
    if size_bytes <= threshold_bytes {
        // Safe: we only just produced `bytes` via serde_json::to_vec.
        let value = serde_json::from_slice(&bytes).expect("round-trip JSON is always valid");
        Payload {
            mode: PayloadMode::Inline,
            summary,
            data: Some(value),
            doc_id: None,
            size_bytes: size_bytes as u64,
            truncated: false,
        }
    } else {
        let doc_id = format!("sha256:{}", hex_sha256(&bytes));
        Payload {
            mode: PayloadMode::Handle,
            summary,
            data: None,
            doc_id: Some(doc_id),
            size_bytes: size_bytes as u64,
            truncated: false,
        }
    }
}

fn hex_sha256(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let digest = hasher.finalize();
    hex_lower(&digest)
}

fn hex_lower(bytes: &[u8]) -> String {
    const LUT: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        out.push(LUT[(b >> 4) as usize] as char);
        out.push(LUT[(b & 0x0f) as usize] as char);
    }
    out
}

/// Minimal caveman-style summary: truncate the intent to 120 chars.
///
/// Phase 0 scope only needs a non-empty, ≤120 char default. Richer summary
/// generation (caveman compressor) is Phase 6.
fn caveman_summary(intent: &str) -> String {
    const MAX: usize = 120;
    let fallback = "req";
    let base = if intent.is_empty() { fallback } else { intent };
    base.chars().take(MAX).collect()
}
