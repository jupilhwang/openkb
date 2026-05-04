//! Request/response/error types for the `ctx_execute` MVP handler (Phase 5b).
//!
//! `ctx_execute` is the "think-in-code" sandbox: a caller sends a script plus
//! language hint, the handler runs it under a timeout, and the captured
//! stdout/stderr/exit-code is wrapped in a v1 response envelope. Large
//! outputs are persisted via [`HandleStore`](crate::ctx_fetch::HandleStore)
//! so they stay out of the LLM context and can be resolved later through
//! [`ctx_fetch`](crate::ctx_fetch::ctx_fetch).

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::ctx_fetch::HandleStoreError;
use crate::envelope::{Envelope, EnvelopeError};

/// Supported script languages for the Phase 5b MVP.
///
/// Values are intentionally narrow — each variant corresponds to a concrete
/// interpreter the sandbox knows how to invoke (`sh -c …`, `python3 -c …`).
/// Extending this enum is an additive (OCP-safe) change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ScriptLang {
    /// POSIX shell via `sh -c <script>`.
    Bash,
    /// Python via `python3 -c <script>`.
    Python,
}

/// Incoming request for [`ctx_execute`](super::handler::ctx_execute).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExecuteRequest {
    /// Which interpreter to dispatch to.
    pub lang: ScriptLang,
    /// Script body. Must be non-empty after trimming.
    pub script: String,
    /// Wall-clock timeout in milliseconds. `None` → [`DEFAULT_TIMEOUT_MS`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_ms: Option<u64>,
}

/// Payload embedded into the response envelope.
///
/// Fields are the minimum set required to reconstruct the caller's outcome:
/// exit status, the two output streams kept separate, and wall time spent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExecutePayload {
    pub exit_code: i32,
    pub stdout: String,
    pub stderr: String,
    pub duration_ms: u64,
}

/// Successful response — always carries a wrapped v1 envelope.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ExecuteResponse {
    pub envelope: Envelope,
}

/// Errors returned by [`ctx_execute`](super::handler::ctx_execute).
#[derive(Debug, Error)]
pub enum ExecuteError {
    /// Caller-visible validation failure (empty script, etc.).
    #[error("invalid execute request: {0}")]
    InvalidRequest(String),

    /// Script ran longer than the requested timeout and was killed.
    #[error("execution timed out after {duration_ms} ms")]
    Timeout { duration_ms: u64 },

    /// Spawn / wait / capture plumbing failed. The payload from the child
    /// process is unrecoverable.
    #[error("sandbox failure: {0}")]
    Sandbox(String),

    /// Propagated from [`HandleStore`](crate::ctx_fetch::HandleStore) when
    /// persisting a large payload.
    #[error("handle store error: {0}")]
    Store(#[from] HandleStoreError),

    /// The wrap helper rejected the response envelope (should not happen for
    /// well-formed inputs; surfaced to aid debugging).
    #[error("failed to wrap execute payload: {0}")]
    Envelope(#[from] EnvelopeError),
}

/// Default wall-clock timeout applied when [`ExecuteRequest::timeout_ms`] is
/// `None`. Matches the master plan (Phase 5b) CPU budget.
pub const DEFAULT_TIMEOUT_MS: u64 = 30_000;

/// Hard upper bound for [`ExecuteRequest::timeout_ms`]. 5 minutes.
///
/// Bounds guard the sandbox against overflow in deadline arithmetic
/// (`Instant + Duration::from_millis(u64::MAX)` panics) and against
/// callers monopolising the sandbox with excessive timeouts.
pub const MAX_TIMEOUT_MS: u64 = 300_000;
