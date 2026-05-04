//! `ctx_stats` — Phase 6 aggregate statistics across memory_blocks + event_log.
//!
//! Produces a bounded payload: event counts by kind, total events, memory
//! block count, and the age (in whole seconds) of the latest session
//! snapshot (if any).

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};

use super::types::{StatsError, StatsPayload};
use crate::envelope::{wrap_res, Envelope, Origin, DEFAULT_INLINE_THRESHOLD};
use crate::event_log::EventStore;
use crate::memory_blocks::{MemoryBlock, MemoryBlockStore};
use crate::snapshot::SNAPSHOT_LATEST_LABEL;

/// MCP intent string emitted on the response envelope.
const INTENT: &str = "ctx_stats";

/// Summary cap, matches the envelope ABI.
const SUMMARY_MAX_CHARS: usize = 120;

/// Aggregate store statistics and return a wrapped response envelope.
///
/// Contract:
/// * `event_counts_by_kind` keys are the `snake_case` strings produced by
///   [`crate::event_log::EventKind::as_str`]; ordering is deterministic
///   (`BTreeMap`).
/// * `snapshot_age_secs` is `None` when no snapshot block exists, otherwise
///   the whole-second delta between `Utc::now()` and the block's
///   `updated_at` (falling back to `created_at` if `updated_at` is `None`).
pub fn ctx_stats(
    memory_store: &MemoryBlockStore,
    event_store: &EventStore,
    origin: Origin,
) -> Result<Envelope, StatsError> {
    let counts = event_store.count_by_kind()?;
    let (event_counts_by_kind, total_events) = stringify_counts(counts);

    let memory_block_count = memory_store.get_stats()?.total as u64;
    let snapshot_age_secs = compute_snapshot_age(memory_store)?;

    let payload = StatsPayload {
        event_counts_by_kind,
        total_events,
        memory_block_count,
        snapshot_age_secs,
    };

    let env_summary = build_env_summary(&payload);
    let envelope = wrap_res(
        origin,
        INTENT,
        &payload,
        env_summary,
        DEFAULT_INLINE_THRESHOLD,
    )?;
    Ok(envelope)
}

/// Convert the typed `HashMap<EventKind, u64>` into the wire-friendly
/// `BTreeMap<String, u64>` (sorted, snake_case keys) and the aggregate total.
fn stringify_counts(
    raw: std::collections::HashMap<crate::event_log::EventKind, u64>,
) -> (BTreeMap<String, u64>, u64) {
    let mut out = BTreeMap::new();
    let mut total = 0u64;
    for (kind, count) in raw {
        total = total.saturating_add(count);
        out.insert(kind.as_str().to_string(), count);
    }
    (out, total)
}

/// Wall-clock age of the `SessionSnapshot_latest` block. Returns:
/// * `Ok(None)`    — no snapshot block exists yet.
/// * `Ok(Some(n))` — age in whole seconds from `updated_at`
///   (or `created_at` if `updated_at` is missing).
fn compute_snapshot_age(store: &MemoryBlockStore) -> Result<Option<u64>, StatsError> {
    let block = match store.get_block(SNAPSHOT_LATEST_LABEL)? {
        Some(b) => b,
        None => return Ok(None),
    };
    Ok(snapshot_age_from_block(&block, Utc::now()))
}

/// Pure helper so the fallback / parse / clamp logic is unit-testable without
/// spinning up a store.
fn snapshot_age_from_block(block: &MemoryBlock, now: DateTime<Utc>) -> Option<u64> {
    let ts_str = block
        .updated_at
        .as_deref()
        .or(block.created_at.as_deref())?;
    let ts = DateTime::parse_from_rfc3339(ts_str).ok()?;
    let delta = now.signed_duration_since(ts.with_timezone(&Utc));
    let secs = delta.num_seconds();
    if secs < 0 {
        Some(0)
    } else {
        Some(secs as u64)
    }
}

/// Envelope-level summary (≤120 chars, Unicode-safe).
fn build_env_summary(p: &StatsPayload) -> String {
    let snap = match p.snapshot_age_secs {
        Some(s) => format!("{s}s"),
        None => "none".to_string(),
    };
    let raw = format!(
        "ctx_stats: events={} blocks={} kinds={} snapshot={}",
        p.total_events,
        p.memory_block_count,
        p.event_counts_by_kind.len(),
        snap,
    );
    raw.chars().take(SUMMARY_MAX_CHARS).collect()
}
