//! Envelope v1 — stable ABI for request / response / event payloads.
//!
//! This module defines the data contract that carries every call through the
//! context-mode pipeline (memory store, session continuity, router, compressor).
//! Phase 0 ships only the foundation layer: types, serde, validation, wrap/unwrap.

pub mod types;
pub mod unwrap;
pub mod validate;
pub mod wrap;

#[cfg(test)]
mod tests;

pub use types::{
    CtxHint, Envelope, EnvelopeError, EnvelopeKind, Origin, Payload, PayloadMode, Ref, Route, Ttl,
    ValidationError,
};
pub use unwrap::unwrap_data;
pub use validate::validate;
pub use wrap::{wrap_evt, wrap_req, wrap_res, wrap_res_inline_forced, DEFAULT_INLINE_THRESHOLD};
