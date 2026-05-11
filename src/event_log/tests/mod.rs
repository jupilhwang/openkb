//! Phase 2 TDD tests for the event log.
//!
//! Covers: kind serde round-trip, append/get, FTS trigger sync (insert+delete),
//! BM25 ranked search, empty-query fast path, count aggregation, duplicate
//! rejection, and envelope validation enforcement.
//!
//! All tests use `Connection::open_in_memory()` via `EventStore::in_memory()`
//! so the suite runs without filesystem side-effects.

mod aggregation;
mod crud;
mod integrity;
mod search;

use chrono::Utc;
use ulid::Ulid;

use crate::envelope::{wrap_evt, Envelope, Origin, DEFAULT_INLINE_THRESHOLD};

use super::types::{Event, EventKind};

// ---------------------------------------------------------------------------
// Shared Fixtures
// ---------------------------------------------------------------------------

pub(super) fn origin() -> Origin {
    Origin {
        tool: "event_log_tests".to_string(),
        agent: "dev".to_string(),
        project: None,
    }
}

pub(super) fn make_envelope(summary_hint: &str) -> Envelope {
    let data = serde_json::json!({ "note": summary_hint });
    let mut env = wrap_evt(
        origin(),
        "event_log.test",
        data,
        summary_hint.to_string(),
        DEFAULT_INLINE_THRESHOLD,
    )
    .expect("wrap_evt must succeed for small inline payloads");
    env.payload.summary = summary_hint.to_string();
    env
}

pub(super) fn make_event(kind: EventKind, summary: &str, tags: &[&str]) -> Event {
    Event {
        id: Ulid::new(),
        kind,
        ts: Utc::now(),
        session: Ulid::new(),
        envelope: make_envelope(summary),
        summary: summary.to_string(),
        tags: tags.iter().map(|s| (*s).to_string()).collect(),
    }
}
