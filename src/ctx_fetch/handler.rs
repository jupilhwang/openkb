//! `ctx_fetch` handler — MVP fetch-on-demand for document handles.
//!
//! Contract: accept a `sha256:<hex>` handle, resolve it through a
//! [`HandleStore`](super::handle_store::HandleStore), and return a v1
//! response envelope carrying the resolved payload inline.
//!
//! MVP scope (Phase 5a):
//! * No writes, no slicing, no TTL enforcement — deferred to Phase 5b.
//! * No MCP server wiring — deferred to the Phase 4 hook adapter.
//! * `payload.mode` is **always** `inline`, regardless of payload size.
//!   Materialising a stored handle into another handle would be a no-op
//!   loop; see [`wrap_res_inline_forced`] for the rationale.

use super::handle_store::HandleStore;
use super::types::{FetchError, FetchRequest, FetchResponse};
use crate::envelope::{wrap_res_inline_forced, Origin};

/// MCP intent string emitted on the response envelope.
const INTENT: &str = "ctx_fetch";

/// Upper bound for `payload.summary` (matches the envelope ABI).
const SUMMARY_MAX_CHARS: usize = 120;

/// Per Phase 5a spec: embed the first 16 chars of `doc_id` into the summary.
const SUMMARY_DOC_ID_CHARS: usize = 16;

const SHA256_PREFIX: &str = "sha256:";
const SHA256_HEX_LEN: usize = 64;

/// Resolve a document handle through `store` and return a wrapped response envelope.
///
/// The returned envelope is guaranteed to be `PayloadMode::Inline` regardless
/// of how large the resolved value is — see module docs.
///
/// Errors:
/// * [`FetchError::InvalidDocId`] — `doc_id` is not `sha256:<64 lowercase hex>`.
/// * [`FetchError::NotFound`] — handle shape is valid but the store has no match.
/// * [`FetchError::Store`] — backend failure.
/// * [`FetchError::Envelope`] — validator rejected the wrapped response
///   (should not happen for well-formed inputs; surfaced to aid debugging).
pub fn ctx_fetch(req: FetchRequest, store: &dyn HandleStore) -> Result<FetchResponse, FetchError> {
    validate_doc_id(&req.doc_id)?;

    let value = store
        .fetch(&req.doc_id)?
        .ok_or_else(|| FetchError::NotFound(req.doc_id.clone()))?;

    let summary = build_summary(&req.doc_id);
    let envelope = wrap_res_inline_forced(default_origin(), INTENT, value, summary)?;

    Ok(FetchResponse { envelope })
}

fn validate_doc_id(doc_id: &str) -> Result<(), FetchError> {
    let Some(hex) = doc_id.strip_prefix(SHA256_PREFIX) else {
        return Err(FetchError::InvalidDocId(doc_id.to_string()));
    };
    if hex.len() != SHA256_HEX_LEN || !hex.bytes().all(is_lower_hex) {
        return Err(FetchError::InvalidDocId(doc_id.to_string()));
    }
    Ok(())
}

fn is_lower_hex(b: u8) -> bool {
    matches!(b, b'0'..=b'9' | b'a'..=b'f')
}

fn build_summary(doc_id: &str) -> String {
    let short: String = doc_id.chars().take(SUMMARY_DOC_ID_CHARS).collect();
    let raw = format!("ctx_fetch: {short}");
    raw.chars().take(SUMMARY_MAX_CHARS).collect()
}

fn default_origin() -> Origin {
    Origin {
        tool: "openkb".to_string(),
        agent: "ctx_fetch".to_string(),
        project: None,
    }
}
