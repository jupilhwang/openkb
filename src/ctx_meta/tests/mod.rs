//! TDD suite for the Phase 6 `ctx_meta` tools.
//!
//! Split into three cohesive submodules — one per handler — so each file
//! stays well under the 200 LOC hard cap and can be read in isolation.
//! Shared fixtures live below and are re-used by every submodule.

mod compress;
mod doctor;
mod stats;

pub(super) use super::{
    ctx_compress, ctx_doctor, ctx_stats, CompressError, CompressPayload, CompressRequest,
    DoctorHealth, DoctorPayload, StatsPayload,
};
pub(super) use crate::envelope::{unwrap_data, validate, EnvelopeKind, Origin};
pub(super) use crate::event_log::EventStore;
pub(super) use crate::memory_blocks::MemoryBlockStore;

pub(super) fn test_origin() -> Origin {
    Origin {
        tool: "openkb".to_string(),
        agent: "ctx_meta_test".to_string(),
        project: None,
    }
}

pub(super) fn empty_stores() -> (MemoryBlockStore, EventStore) {
    (
        MemoryBlockStore::in_memory().expect("in-memory memory block store"),
        EventStore::in_memory().expect("in-memory event store"),
    )
}
