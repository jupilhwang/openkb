//! `ctx_meta` — Phase 6 context metadata tools (G4, final group).
//!
//! Three small handlers that observe and summarise the context-mode pipeline:
//! * [`ctx_compress`] — deterministic caveman summariser for JSON payloads.
//! * [`ctx_doctor`]   — health probe across memory_blocks, event_log, snapshot.
//! * [`ctx_stats`]    — aggregate event counts + block count + snapshot age.
//!
//! All three return a v1 response envelope via
//! [`crate::envelope::wrap_res`] (payloads are bounded by construction, so
//! the inline threshold is never tripped).

pub mod compress;
pub mod doctor;
pub mod stats;
pub mod types;

#[cfg(test)]
mod tests;

pub use compress::ctx_compress;
pub use doctor::ctx_doctor;
pub use stats::ctx_stats;
pub use types::{
    CompressError, CompressPayload, CompressRequest, DoctorError, DoctorHealth, DoctorIssue,
    DoctorPayload, DoctorRequest, StatsError, StatsPayload, StatsRequest, DEFAULT_MAX_CHARS,
    MAX_SUMMARY_CHARS,
};
