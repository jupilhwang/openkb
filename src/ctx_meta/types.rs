//! Request / response / error types for the three `ctx_meta` tools
//! (Phase 6 — `ctx_compress`, `ctx_doctor`, `ctx_stats`).
//!
//! All three tools emit small, bounded payloads that always wrap inline via
//! [`crate::envelope::wrap_res`]. They are co-located because they share the
//! same observational/metadata role and the same ABI discipline
//! (`#[serde(deny_unknown_fields)]`, `thiserror`-based error enums).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::envelope::EnvelopeError;
use crate::event_log::EventLogError;

// ---------------------------------------------------------------------------
// ctx_compress
// ---------------------------------------------------------------------------

/// Default cap for the produced summary when `max_chars` is not supplied.
/// Matches the envelope ABI limit (≤120 chars) so the default never forces a
/// post-truncation on the caller side.
pub const DEFAULT_MAX_CHARS: usize = 120;

/// Upper bound for `max_chars`, mirroring the envelope `payload.summary` cap.
/// A request above this bound is rejected so the caller can't request a
/// summary that the envelope validator would later refuse.
pub const MAX_SUMMARY_CHARS: usize = 120;

/// Incoming request for [`super::ctx_compress`].
///
/// `source` is the raw JSON value to summarize. `max_chars` caps the produced
/// `compressed_summary`; `None` → [`DEFAULT_MAX_CHARS`].
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CompressRequest {
    pub source: serde_json::Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_chars: Option<usize>,
}

/// Payload wrapped into the `ctx_compress` response envelope.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CompressPayload {
    /// Deterministic caveman-style digest; ≤ `max_chars` chars (Unicode-safe
    /// via `chars().take(...)`).
    pub compressed_summary: String,
    /// Serialized size (in bytes) of `source`. Same basis as envelope sizing.
    pub original_size_bytes: usize,
    /// `compressed_summary_bytes / original_size_bytes`, clamped to `0.0..=1.0`.
    /// `0.0` when `original_size_bytes == 0` (nothing to compress).
    pub reduction_ratio: f64,
}

/// Errors surfaced by [`super::ctx_compress`].
#[derive(Debug, Error)]
pub enum CompressError {
    #[error("envelope error: {0}")]
    Envelope(#[from] EnvelopeError),

    #[error("invalid request: {0}")]
    InvalidRequest(String),
}

// ---------------------------------------------------------------------------
// ctx_doctor
// ---------------------------------------------------------------------------

/// Placeholder request for [`super::ctx_doctor`]. The handler currently takes
/// no caller-provided arguments; the type exists so options can be added
/// without breaking the ABI (`deny_unknown_fields` forbids typos at parse
/// time).
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DoctorRequest {}

/// Health verdict produced by [`super::ctx_doctor`].
///
/// Serialized as lowercase (`green` / `yellow` / `red`) so the wire form is
/// stable across DB dumps and logs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DoctorHealth {
    Green,
    Yellow,
    Red,
}

/// A single doctor finding.
///
/// `severity` is kept as a string (`"info"` / `"warning"` / `"critical"`)
/// rather than a typed enum so the doctor can evolve new levels without
/// breaking existing consumers. `message` is human-readable.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DoctorIssue {
    pub severity: String,
    pub message: String,
}

/// Payload wrapped into the `ctx_doctor` response envelope.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DoctorPayload {
    pub health: DoctorHealth,
    pub issues: Vec<DoctorIssue>,
    pub event_log_rows: u64,
    pub memory_block_rows: u64,
    pub snapshot_present: bool,
}

/// Errors surfaced by [`super::ctx_doctor`]. Store-level failures are
/// translated into `Red` diagnostic findings inside the response payload;
/// these variants surface only when wrapping itself fails.
#[derive(Debug, Error)]
pub enum DoctorError {
    #[error("envelope error: {0}")]
    Envelope(#[from] EnvelopeError),
}

// ---------------------------------------------------------------------------
// ctx_stats
// ---------------------------------------------------------------------------

/// Placeholder request for [`super::ctx_stats`]; see [`DoctorRequest`].
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StatsRequest {}

/// Payload wrapped into the `ctx_stats` response envelope.
///
/// `event_counts_by_kind` uses a `BTreeMap` so serialization ordering is
/// deterministic — snapshot testing and eyeballing DB dumps stay stable.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StatsPayload {
    pub event_counts_by_kind: BTreeMap<String, u64>,
    pub total_events: u64,
    pub memory_block_count: u64,
    /// Wall-clock age of the latest `SessionSnapshot_latest` block, in
    /// whole seconds. `None` when no snapshot exists yet.
    pub snapshot_age_secs: Option<u64>,
}

/// Errors surfaced by [`super::ctx_stats`].
#[derive(Debug, Error)]
pub enum StatsError {
    #[error("envelope error: {0}")]
    Envelope(#[from] EnvelopeError),

    #[error("memory store error: {0}")]
    MemoryStore(#[from] crate::error::OpenkbError),

    #[error("event log error: {0}")]
    EventLog(#[from] EventLogError),
}
