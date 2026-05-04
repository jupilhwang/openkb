//! Request / response / error types for the `ctx_resume` handler (Phase 3).
//!
//! `ctx_resume` returns a caveman-compressed digest — the goal is to keep
//! the resume envelope small enough (<5 KiB) that a recovering session
//! can pay a bounded context-restore cost regardless of how much history
//! accumulated. The digest is therefore deliberately narrow: a
//! [`SnapshotRef`] projection of the full `SnapshotV1` and a
//! [`EventDigest`] per replayed event (id/kind/ts/summary only).

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::event_log::EventKind;

/// Default value for [`ResumeRequest::k`]. Ten events balances recall
/// coverage with the <5 KiB resume-envelope budget.
fn default_k() -> usize {
    10
}

/// Incoming request body for `ctx_resume`.
///
/// `k`, `since`, `tags`, and `query` are all optional in the wire format and
/// composable:
/// * `query` flips the event-selection path from *most recent* to FTS5 BM25.
/// * `since` restricts to events whose `ts >= since` (only in the recent path
///   — `query` ignores it; FTS5 has no native ordering by ts).
/// * `tags` apply AND semantics as a post-filter after the primary selection.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ResumeRequest {
    /// Top-K events to include. Default 10; handler enforces `1..=100`.
    #[serde(default = "default_k")]
    pub k: usize,

    /// Optional RFC3339 timestamp filter; only applies to the recent path.
    #[serde(default)]
    pub since: Option<DateTime<Utc>>,

    /// Tags that MUST all be present on an event for it to be returned.
    #[serde(default)]
    pub tags: Vec<String>,

    /// Optional FTS5 query. When present, events are selected by BM25 rank
    /// instead of by recency.
    #[serde(default)]
    pub query: Option<String>,
}

/// Caveman projection of [`crate::snapshot::SnapshotV1`] — only the fields
/// the resume summary actually needs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SnapshotRef {
    pub task: String,
    pub branch: String,
    pub pdca_phase: String,
    pub next_action: String,
}

/// Single-event digest carried inside [`ResumePayload::events`].
///
/// `summary` is the row-level summary recorded by the event log; it is
/// already caveman-compressed to ≤120 chars by the Phase 2 append contract.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EventDigest {
    /// ULID as uppercase Crockford string.
    pub id: String,
    pub kind: EventKind,
    pub ts: DateTime<Utc>,
    pub summary: String,
}

/// Response payload wrapped by the `ctx_resume` envelope.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResumePayload {
    pub snapshot: Option<SnapshotRef>,
    pub events: Vec<EventDigest>,
    /// One-line digest, ≤120 chars. Duplicated in `envelope.payload.summary`
    /// so the envelope validator and the payload agree.
    pub caveman_summary: String,
}

/// Failure modes surfaced by [`crate::ctx_resume::ctx_resume`].
#[derive(Debug, Error)]
pub enum ResumeError {
    #[error("snapshot error: {0}")]
    Snapshot(#[from] crate::snapshot::SnapshotError),

    #[error("event log error: {0}")]
    EventLog(#[from] crate::event_log::EventLogError),

    #[error("envelope error: {0}")]
    Envelope(#[from] crate::envelope::EnvelopeError),

    /// `k` outside `1..=100`, or any other caller-side precondition failure.
    #[error("invalid request: {0}")]
    InvalidRequest(String),
}
