//! Request/response/error types for the `ctx_fetch` MVP handler.
//!
//! `ctx_fetch` is the read-only half of the fetch-on-demand story: given a
//! `sha256:<hex>` document handle, it resolves the payload through a
//! [`HandleStore`](super::handle_store::HandleStore) and wraps it in a v1
//! response envelope. Writes, TTL enforcement, and persistent storage are
//! deferred to Phase 5b.

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::envelope::{Envelope, EnvelopeError};

/// Incoming request payload: a single document handle to resolve.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FetchRequest {
    pub doc_id: String,
}

/// Successful response — always carries a wrapped v1 envelope.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FetchResponse {
    pub envelope: Envelope,
}

/// Errors raised by the [`HandleStore`](super::handle_store::HandleStore) trait.
///
/// Kept as its own type so implementations can surface backend-specific
/// failures (I/O, corruption, etc.) without leaking those concerns into the
/// MVP handler contract.
#[derive(Debug, Error)]
pub enum HandleStoreError {
    #[error("handle store backend failure: {0}")]
    Backend(String),

    /// A `RwLock` / `Mutex` guard could not be acquired because another
    /// thread panicked while holding the lock. Surfacing this as a typed
    /// error (rather than `.expect()`-panicking) lets the handler return
    /// `FetchError::Store(..)` and keeps poison-recovery a caller decision.
    #[error("handle store lock poisoned: {0}")]
    Poisoned(String),
}

/// Errors returned by [`ctx_fetch`](super::handler::ctx_fetch).
///
/// Modeled as an MCP tool error: each variant maps to a stable error code a
/// caller can branch on without string matching.
#[derive(Debug, Error)]
pub enum FetchError {
    /// `doc_id` does not match the `sha256:<64-hex>` shape.
    #[error("invalid doc_id format: {0}")]
    InvalidDocId(String),

    /// `doc_id` is well-formed but the store has no such handle.
    #[error("handle not found: {0}")]
    NotFound(String),

    /// Backend returned a failure while resolving the handle.
    #[error("handle store error: {0}")]
    Store(#[from] HandleStoreError),

    /// The resolved payload could not be wrapped into a valid envelope.
    #[error("failed to wrap fetched payload: {0}")]
    Envelope(#[from] EnvelopeError),
}
