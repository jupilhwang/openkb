//! TDD suite for the `ctx_execute` MVP handler (Phase 5b).
//!
//! Split into two cohesive submodules:
//! * [`core`]      — original MVP handler contract (10 tests).
//! * [`hardening`] — G3 iteration 2 hardening for F1–F4
//!   (memory cap, bounded capture, process-group kill, timeout
//!   validation — 5 tests, some cfg-gated).
//!
//! Shared fixtures live below and are re-used by both submodules.

mod core;
mod hardening;

pub(super) use super::{ctx_execute, ExecuteError, ExecuteRequest, ExecuteResponse, ScriptLang};
pub(super) use crate::ctx_fetch::{HandleStore, InMemoryHandleStore};
pub(super) use crate::envelope::{validate, EnvelopeKind, Origin, PayloadMode};

/// Timeout used by every test that is expected to finish promptly. Keep
/// generous enough to absorb CI jitter without masking real hangs.
pub(super) const FAST_TIMEOUT_MS: u64 = 5_000;

pub(super) fn test_origin() -> Origin {
    Origin {
        tool: "openkb".to_string(),
        agent: "ctx_execute_test".to_string(),
        project: None,
    }
}

pub(super) fn bash_req(script: &str) -> ExecuteRequest {
    ExecuteRequest {
        lang: ScriptLang::Bash,
        script: script.to_string(),
        timeout_ms: Some(FAST_TIMEOUT_MS),
    }
}

pub(super) fn req_raw(lang: ScriptLang, script: &str, timeout_ms: u64) -> ExecuteRequest {
    ExecuteRequest {
        lang,
        script: script.to_string(),
        timeout_ms: Some(timeout_ms),
    }
}

pub(super) fn run(req: ExecuteRequest, store: &InMemoryHandleStore) -> ExecuteResponse {
    ctx_execute(req, store, test_origin()).expect("expected Ok(..) for a well-formed request")
}
