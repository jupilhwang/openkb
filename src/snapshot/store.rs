//! Phase 1: `recall_snapshot` — additive helper that reads the latest
//! `SessionSnapshot_latest` memory block and wraps it in an envelope.
//!
//! Deliberately minimal: uses the existing `MemoryBlockStore::get_block`
//! read API so the existing recall path stays untouched (Option A in the
//! Phase 1 brief). Server/CLI wiring is Phase 4 territory.

use crate::envelope::{Envelope, Origin};
use crate::memory_blocks::MemoryBlockStore;

use super::types::{SnapshotError, SnapshotV1, SNAPSHOT_LATEST_LABEL};

/// Read the `SessionSnapshot_latest` block, parse it, and wrap it into a
/// validated Evt envelope with the canonical snapshot router hints.
///
/// Returns:
/// * `Ok(Some(envelope))` when a snapshot block is present.
/// * `Ok(None)` when no snapshot has been recorded yet.
/// * `Err(SnapshotError::Store)` for underlying storage failures.
/// * `Err(SnapshotError::Envelope)` if wrapping produces an invalid envelope
///   (shouldn't happen — the snapshot payload is always below the inline
///   threshold — but surfaced rather than unwrapped so callers can react).
pub fn recall_snapshot(
    store: &MemoryBlockStore,
    origin: Origin,
) -> Result<Option<Envelope>, SnapshotError> {
    let block = match store.get_block(SNAPSHOT_LATEST_LABEL)? {
        Some(b) => b,
        None => return Ok(None),
    };
    let snapshot = SnapshotV1::from_content(&block.content)?;
    let envelope = snapshot.to_envelope(origin)?;
    Ok(Some(envelope))
}
