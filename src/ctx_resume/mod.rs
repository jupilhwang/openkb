//! `ctx_resume` — resume a session from the latest snapshot + recent events (Phase 3).
//!
//! Public surface:
//! * [`ctx_resume`] — handler entry point.
//! * [`ResumeRequest`] / [`ResumePayload`] / [`ResumeError`] — request/response/error types.
//! * [`SnapshotRef`] / [`EventDigest`] — caveman-compressed payload pieces.

pub mod caveman;
pub mod handler;
pub mod types;

#[cfg(test)]
mod tests;

pub use handler::ctx_resume;
pub use types::{EventDigest, ResumeError, ResumePayload, ResumeRequest, SnapshotRef};
