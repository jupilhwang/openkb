//! `ctx_execute` handler — Phase 5b MVP.
//!
//! Contract: run `script` under `lang`, capture its three observable outputs
//! (exit code, stdout, stderr) plus wall-clock duration, then wrap the result
//! in a v1 response envelope. If the serialized payload exceeds the inline
//! threshold, it is first persisted through the caller-supplied
//! [`HandleStore`] so the returned handle is resolvable by a later
//! [`ctx_fetch`](crate::ctx_fetch::ctx_fetch) call.

use super::sandbox::run_sandboxed;
use super::types::{
    ExecuteError, ExecutePayload, ExecuteRequest, ExecuteResponse, DEFAULT_TIMEOUT_MS,
    MAX_TIMEOUT_MS,
};
use crate::ctx_fetch::HandleStore;
use crate::envelope::{wrap_res, Origin, DEFAULT_INLINE_THRESHOLD};

/// MCP intent string emitted on the response envelope.
const INTENT: &str = "ctx_execute";

/// Upper bound for `payload.summary` (matches the envelope ABI).
const SUMMARY_MAX_CHARS: usize = 120;

/// Execute a script in the sandbox and return a wrapped response envelope.
///
/// Errors:
/// * [`ExecuteError::InvalidRequest`] — `script` is empty after trimming.
/// * [`ExecuteError::Timeout`] — wall-clock timeout exceeded.
/// * [`ExecuteError::Sandbox`] — spawn/capture plumbing failure.
/// * [`ExecuteError::Store`] — handle persistence failed for a large payload.
/// * [`ExecuteError::Envelope`] — validator rejected the wrapped response
///   (should not happen for well-formed inputs).
pub fn ctx_execute(
    req: ExecuteRequest,
    store: &dyn HandleStore,
    origin: Origin,
) -> Result<ExecuteResponse, ExecuteError> {
    if req.script.trim().is_empty() {
        return Err(ExecuteError::InvalidRequest(
            "script is empty after trimming".to_string(),
        ));
    }

    let timeout_ms = req.timeout_ms.unwrap_or(DEFAULT_TIMEOUT_MS);
    if timeout_ms == 0 || timeout_ms > MAX_TIMEOUT_MS {
        return Err(ExecuteError::InvalidRequest(format!(
            "timeout_ms must be in 1..={MAX_TIMEOUT_MS}, got {timeout_ms}"
        )));
    }
    let outcome = run_sandboxed(req.lang, &req.script, timeout_ms)?;

    let payload = ExecutePayload {
        exit_code: outcome.exit_code,
        stdout: outcome.stdout,
        stderr: outcome.stderr,
        duration_ms: outcome.duration_ms,
    };

    let payload_value = serde_json::to_value(&payload)
        .map_err(|e| ExecuteError::Sandbox(format!("payload serialize: {e}")))?;

    persist_if_oversized(store, &payload_value)?;

    let summary = build_summary(&payload);
    let envelope = wrap_res(
        origin,
        INTENT,
        payload_value,
        summary,
        DEFAULT_INLINE_THRESHOLD,
    )?;
    Ok(ExecuteResponse { envelope })
}

/// Write `value` into `store` when its serialized size would trigger handle
/// mode in the wrap helper. Keeps the size check co-located with the persist
/// call so `wrap_res`'s later decision can't diverge from what we persisted.
fn persist_if_oversized(
    store: &dyn HandleStore,
    value: &serde_json::Value,
) -> Result<(), ExecuteError> {
    let serialized_len = serde_json::to_vec(value)
        .map_err(|e| ExecuteError::Sandbox(format!("payload sizing: {e}")))?
        .len();
    if serialized_len > DEFAULT_INLINE_THRESHOLD {
        store.write(value)?;
    }
    Ok(())
}

/// Caveman summary for the response envelope.
///
/// Structured metadata (`exit=…B out=…B err=…B dur=…ms`) so the router can
/// branch without materialising the payload, and small enough to survive the
/// 120-char ABI cap even for multi-digit exit codes and large outputs.
/// Intentionally does not quote stdout/stderr content — the body lives in
/// `payload.data` (inline) or behind `payload.doc_id` (handle mode).
fn build_summary(p: &ExecutePayload) -> String {
    let raw = format!(
        "ctx_execute: exit={} out={}B err={}B dur={}ms",
        p.exit_code,
        p.stdout.len(),
        p.stderr.len(),
        p.duration_ms
    );
    raw.chars().take(SUMMARY_MAX_CHARS).collect()
}
