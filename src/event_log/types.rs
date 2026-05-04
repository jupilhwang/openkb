//! Data types for the event log.
//!
//! * [`EventKind`] — enumerates the six event categories captured in Phase 2.
//! * [`Event`] — one row in `event_log`, carrying the full envelope for replay.
//! * [`EventHit`] — one row from a BM25 search, with its FTS rank attached.
//! * [`EventLogError`] — all failure modes surfaced by the event log module.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use ulid::Ulid;

use crate::envelope::{Envelope, ValidationError};

/// Kind of event captured in the event log.
///
/// Serialized as `snake_case` strings so the column values are stable and
/// human-readable across DB dumps.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EventKind {
    /// Session opened (first event for a new session ULID).
    SessionStart,
    /// Tool about to execute; body is the request envelope.
    BeforeTool,
    /// Tool finished; body is the response envelope.
    AfterTool,
    /// Context compaction fired — informational checkpoint.
    Compact,
    /// Unhandled failure surfaced to the caller.
    Error,
    /// Orchestration decision (e.g., ACT `ITERATE` vs `STANDARDIZE`).
    Decision,
}

impl EventKind {
    /// Stable, column-safe string form. Must round-trip with [`EventKind::parse`].
    pub fn as_str(self) -> &'static str {
        match self {
            EventKind::SessionStart => "session_start",
            EventKind::BeforeTool => "before_tool",
            EventKind::AfterTool => "after_tool",
            EventKind::Compact => "compact",
            EventKind::Error => "error",
            EventKind::Decision => "decision",
        }
    }

    /// Parse the column form. Returns `None` for unknown strings.
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "session_start" => EventKind::SessionStart,
            "before_tool" => EventKind::BeforeTool,
            "after_tool" => EventKind::AfterTool,
            "compact" => EventKind::Compact,
            "error" => EventKind::Error,
            "decision" => EventKind::Decision,
            _ => return None,
        })
    }
}

/// A single event row.
///
/// `envelope` is always carried so the event can be replayed verbatim; the
/// `summary` field mirrors `envelope.payload.summary` for FTS indexing and
/// cheap display without re-parsing the envelope JSON.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Event {
    pub id: Ulid,
    pub kind: EventKind,
    pub ts: DateTime<Utc>,
    pub session: Ulid,
    pub envelope: Envelope,
    pub summary: String,
    #[serde(default)]
    pub tags: Vec<String>,
}

/// A search hit: an event paired with its FTS5 BM25 rank.
///
/// `rank` is the raw `bm25(event_log_fts)` value — lower (more negative)
/// means a better match. Ties are broken by insertion order (SQLite rowid).
#[derive(Debug, Clone, PartialEq)]
pub struct EventHit {
    pub event: Event,
    pub rank: f64,
}

/// Failure modes for the event log module.
#[derive(Debug, Error)]
pub enum EventLogError {
    /// Underlying SQLite / rusqlite failure.
    #[error("database error: {0}")]
    Db(#[from] rusqlite::Error),

    /// JSON (de)serialization failure (envelope, tags).
    #[error("serde JSON error: {0}")]
    Json(#[from] serde_json::Error),

    /// `append()` called with an envelope that fails [`crate::envelope::validate`].
    #[error("envelope failed validation: {0:?}")]
    InvalidEnvelope(Vec<ValidationError>),

    /// A persisted column could not be parsed as a ULID.
    #[error("invalid ULID in column `{column}`: {value}")]
    InvalidUlid { column: &'static str, value: String },

    /// A persisted `kind` column held an unknown value.
    #[error("unknown event kind: {0}")]
    UnknownKind(String),

    /// A persisted `ts` column could not be parsed as RFC3339.
    #[error("invalid timestamp in column `ts`: {0}")]
    InvalidTimestamp(String),

    /// Filesystem error when opening the store on a real path.
    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),

    /// Attempted to `append` an event whose ULID already exists.
    #[error("duplicate event id: {0}")]
    Duplicate(Ulid),

    /// `Event::summary` (the row/FTS-indexed text) disagrees with
    /// `Event::envelope.payload.summary` (what replay surfaces). Indexing a
    /// row whose summary doesn't match the envelope makes FTS hits point
    /// at content the envelope cannot reproduce, so `append` rejects it.
    #[error("summary mismatch: row={row:?} envelope={envelope:?}")]
    SummaryMismatch { row: String, envelope: String },
}

/// Convenience alias.
pub type Result<T> = std::result::Result<T, EventLogError>;
