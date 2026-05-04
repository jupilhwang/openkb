//! `ctx_resume` handler — combines the latest session snapshot and a small
//! slice of recent (or FTS5-matched) events into a single, caveman-compressed
//! resume envelope.
//!
//! Contract:
//! * `k` must be `1..=100`.
//! * When `query` is `Some`, events are selected via FTS5 BM25 over
//!   `summary + tags` (ignoring `since` — FTS5 has no native ts filter).
//! * When `query` is `None`, events are selected by recency
//!   (`EventStore::recent(k, since)`).
//! * `tags`, when non-empty, apply AND semantics as a post-filter.
//! * The wrapped envelope is **always** inline — the whole point of
//!   `ctx_resume` is to return a bounded-cost bootstrap payload, not to
//!   materialise more handles the caller would then have to resolve.

use super::caveman::build_caveman_summary;
use super::types::{EventDigest, ResumeError, ResumePayload, ResumeRequest, SnapshotRef};
use crate::envelope::{unwrap_data, wrap_res_inline_forced, CtxHint, Envelope, Origin, Route, Ttl};
use crate::event_log::{Event, EventStore};
use crate::memory_blocks::MemoryBlockStore;
use crate::snapshot::{recall_snapshot, SnapshotV1};

/// MCP intent string emitted on the response envelope.
const INTENT: &str = "ctx_resume";

/// Valid range for `ResumeRequest::k`. Lower bound blocks degenerate empty
/// requests; upper bound keeps the resume payload inside the <5 KiB target
/// even when every event maxes out its 120-char summary.
const K_MIN: usize = 1;
const K_MAX: usize = 100;

/// Router importance for resume envelopes. High (0.9) because losing a
/// resume payload defeats the point of Phase 3; strictly below 1.0 so the
/// snapshot block itself (which the resume references) still wins a tie.
const RESUME_IMPORTANCE: f64 = 0.9;

/// Resume a session.
///
/// Returns an inline response envelope whose `data` is a
/// [`ResumePayload`] and whose `summary` matches `payload.caveman_summary`.
///
/// Errors:
/// * [`ResumeError::InvalidRequest`] — `k` outside `1..=100`, or the
///   snapshot envelope is somehow missing its inline data.
/// * [`ResumeError::Snapshot`] — underlying snapshot recall failure.
/// * [`ResumeError::EventLog`] — underlying event-log backend failure.
/// * [`ResumeError::Envelope`] — the wrapped envelope failed ABI validation
///   (should not happen for well-formed inputs; surfaced to aid debugging).
pub fn ctx_resume(
    req: ResumeRequest,
    snapshot_store: &MemoryBlockStore,
    event_store: &EventStore,
    origin: Origin,
) -> Result<Envelope, ResumeError> {
    validate_k(req.k)?;

    let snapshot_ref = load_snapshot_ref(snapshot_store, origin.clone())?;
    let raw_events = select_events(event_store, &req)?;
    let filtered = filter_by_tags(raw_events, &req.tags);
    let digests = digest_events(filtered);

    let caveman = build_caveman_summary(snapshot_ref.as_ref(), &digests);
    let payload = ResumePayload {
        snapshot: snapshot_ref,
        events: digests,
        caveman_summary: caveman.clone(),
    };

    let mut env = wrap_res_inline_forced(origin, INTENT, &payload, caveman)?;
    env.ctx_hint = Some(CtxHint {
        importance: Some(RESUME_IMPORTANCE),
        ttl: Some(Ttl::Session),
        compress_as_event: Some(false),
        route: Some(Route::Inline),
    });
    Ok(env)
}

fn validate_k(k: usize) -> Result<(), ResumeError> {
    if !(K_MIN..=K_MAX).contains(&k) {
        return Err(ResumeError::InvalidRequest(format!(
            "k must be in {K_MIN}..={K_MAX}, got {k}"
        )));
    }
    Ok(())
}

fn load_snapshot_ref(
    store: &MemoryBlockStore,
    origin: Origin,
) -> Result<Option<SnapshotRef>, ResumeError> {
    let env = match recall_snapshot(store, origin)? {
        Some(env) => env,
        None => return Ok(None),
    };
    let snap: SnapshotV1 = unwrap_data(&env)?.ok_or_else(|| {
        ResumeError::InvalidRequest("snapshot envelope missing inline data".to_string())
    })?;
    Ok(Some(SnapshotRef {
        task: snap.task,
        branch: snap.branch,
        pdca_phase: snap.pdca_phase,
        next_action: snap.next_action,
    }))
}

fn select_events(store: &EventStore, req: &ResumeRequest) -> Result<Vec<Event>, ResumeError> {
    match &req.query {
        Some(q) => Ok(store
            .search(q, req.k)?
            .into_iter()
            .map(|hit| hit.event)
            .collect()),
        None => Ok(store.recent(req.k, req.since)?),
    }
}

fn filter_by_tags(events: Vec<Event>, required: &[String]) -> Vec<Event> {
    if required.is_empty() {
        return events;
    }
    events
        .into_iter()
        .filter(|e| required.iter().all(|t| e.tags.iter().any(|et| et == t)))
        .collect()
}

fn digest_events(events: Vec<Event>) -> Vec<EventDigest> {
    events
        .into_iter()
        .map(|e| EventDigest {
            id: e.id.to_string(),
            kind: e.kind,
            ts: e.ts,
            summary: e.summary,
        })
        .collect()
}
