//! Phase 1: Session Snapshot module — envelope-wrapped `SessionSnapshot_*`
//! memory blocks so recall returns structured envelopes instead of
//! free-form strings.
//!
//! Scope:
//! - `types::SnapshotV1` — canonical payload shape (serde derive).
//! - `types::SnapshotV1::to_envelope` — wrap the snapshot via `wrap_evt`
//!   with the canonical intent and router hints.
//! - `store::recall_snapshot` — additive helper that reads
//!   `SessionSnapshot_latest` and returns `Option<Envelope>`.
//!
//! Deliberately non-goals for Phase 1:
//! - Mutating existing `memory_blocks::recall` / store CRUD.
//! - CLI or server wiring (Phase 4 territory).

pub mod store;
pub mod types;

#[cfg(test)]
mod tests;

pub use store::recall_snapshot;
pub use types::{
    SnapshotError, SnapshotParseError, SnapshotV1, SNAPSHOT_INTENT, SNAPSHOT_LATEST_LABEL,
};
