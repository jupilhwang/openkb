//! Unit tests for the Phase 1 Session Snapshot module.
//!
//! RED-first: these tests describe the target behaviour; stubs in
//! `types.rs` / `store.rs` panic with `unimplemented!()` until the impl
//! lands, so every assertion here fails before the GREEN commit.

use super::store::recall_snapshot;
use super::types::{SnapshotV1, SNAPSHOT_INTENT, SNAPSHOT_LATEST_LABEL};
use crate::envelope::{unwrap_data, EnvelopeKind, Origin, PayloadMode, Route, Ttl};
use crate::memory_blocks::{MemoryBlock, MemoryBlockStore};

// --- fixtures -------------------------------------------------------------

fn sample_origin() -> Origin {
    Origin {
        tool: "openkb".to_string(),
        agent: "memory".to_string(),
        project: Some("openkb-context-mode".to_string()),
    }
}

fn sample_snapshot() -> SnapshotV1 {
    SnapshotV1 {
        task: "phase-1 session snapshot standardization".to_string(),
        branch: "feature/openkb-context-mode-v1".to_string(),
        worktree: "/Users/jhwang/.config/opencode/.worktrees/openkb-context-mode".to_string(),
        pdca_phase: "DO".to_string(),
        progress: "types + store scaffolded".to_string(),
        next_action: "wire recall_snapshot".to_string(),
        carryover: vec!["revisit envelope tests split".to_string()],
    }
}

fn make_store() -> MemoryBlockStore {
    MemoryBlockStore::in_memory().expect("in-memory store")
}

fn insert_snapshot_block(store: &MemoryBlockStore, content: &str) {
    let mut block = MemoryBlock {
        label: SNAPSHOT_LATEST_LABEL.to_string(),
        content: content.to_string(),
        ..Default::default()
    };
    block.importance = 1.0;
    block.tags = vec!["session-snapshot".to_string()];
    store.set_block(&block).expect("insert snapshot");
}

// --- tests ----------------------------------------------------------------

#[test]
fn test_snapshot_v1_roundtrip_via_envelope() {
    let original = sample_snapshot();
    let envelope = original
        .to_envelope(sample_origin())
        .expect("wrap snapshot into envelope");

    assert_eq!(envelope.payload.mode, PayloadMode::Inline);
    let recovered: SnapshotV1 = unwrap_data(&envelope)
        .expect("unwrap envelope")
        .expect("inline data present");
    assert_eq!(recovered, original);
}

#[test]
fn test_recall_snapshot_returns_envelope_when_block_exists() {
    let store = make_store();
    let content = "\
task: phase-1 session snapshot standardization
branch: feature/openkb-context-mode-v1
worktree: /Users/jhwang/.config/opencode/.worktrees/openkb-context-mode
pdca_phase: DO
progress: types + store scaffolded
next_action: wire recall_snapshot
carryover:
- revisit envelope tests split
";
    insert_snapshot_block(&store, content);

    let envelope = recall_snapshot(&store, sample_origin())
        .expect("recall succeeds")
        .expect("snapshot block present returns Some(envelope)");

    assert_eq!(envelope.kind, EnvelopeKind::Evt);
    assert_eq!(envelope.intent, SNAPSHOT_INTENT);

    let snap: SnapshotV1 = unwrap_data(&envelope)
        .expect("unwrap envelope")
        .expect("inline data");
    assert_eq!(snap.task, "phase-1 session snapshot standardization");
    assert_eq!(snap.branch, "feature/openkb-context-mode-v1");
    assert_eq!(snap.pdca_phase, "DO");
    assert_eq!(snap.carryover, vec!["revisit envelope tests split"]);
}

#[test]
fn test_recall_snapshot_returns_none_when_missing() {
    let store = make_store();
    let result = recall_snapshot(&store, sample_origin()).expect("recall succeeds");
    assert!(result.is_none());
}

#[test]
fn test_snapshot_envelope_has_importance_1_0() {
    let envelope = sample_snapshot().to_envelope(sample_origin()).unwrap();
    let hint = envelope
        .ctx_hint
        .as_ref()
        .expect("ctx_hint populated on snapshot envelope");
    assert_eq!(hint.importance, Some(1.0));
    assert_eq!(hint.ttl, Some(Ttl::Session));
    assert_eq!(hint.route, Some(Route::Inline));
}

#[test]
fn test_snapshot_envelope_summary_under_120_chars() {
    let mut snap = sample_snapshot();
    snap.task = "a".repeat(500);
    let envelope = snap.to_envelope(sample_origin()).unwrap();
    let summary = &envelope.payload.summary;
    let count = summary.chars().count();
    assert!(
        count <= 120,
        "summary must be ≤120 chars, got {count}: {summary:?}"
    );
    assert!(!summary.is_empty(), "summary must be non-empty");
}

#[test]
fn test_snapshot_envelope_kind_is_evt() {
    let envelope = sample_snapshot().to_envelope(sample_origin()).unwrap();
    assert_eq!(envelope.kind, EnvelopeKind::Evt);
}

#[test]
fn test_intent_is_session_snapshot() {
    let envelope = sample_snapshot().to_envelope(sample_origin()).unwrap();
    assert_eq!(envelope.intent, SNAPSHOT_INTENT);
    assert_eq!(SNAPSHOT_INTENT, "session_snapshot");
}

// --- from_content parser validation --------------------------------------

use super::types::SnapshotParseError;

#[test]
fn test_from_content_rejects_empty() {
    for empty in ["", "   ", "\n\n", "\t \n  \t"] {
        let err = SnapshotV1::from_content(empty)
            .expect_err(&format!("expected EmptyContent error for {empty:?}"));
        assert!(
            matches!(err, SnapshotParseError::EmptyContent),
            "case {empty:?}: unexpected error {err:?}"
        );
    }
}

#[test]
fn test_from_content_rejects_missing_task() {
    let content = "\
branch: feature/foo
worktree: /tmp/wt
pdca_phase: DO
";
    let err = SnapshotV1::from_content(content).expect_err("missing task must error");
    match err {
        SnapshotParseError::MissingRequiredField(field) => assert_eq!(field, "task"),
        other => panic!("expected MissingRequiredField(task), got {other:?}"),
    }
}

#[test]
fn test_from_content_rejects_missing_branch() {
    let content = "\
task: phase-1 finalize
worktree: /tmp/wt
pdca_phase: DO
";
    let err = SnapshotV1::from_content(content).expect_err("missing branch must error");
    match err {
        SnapshotParseError::MissingRequiredField(field) => assert_eq!(field, "branch"),
        other => panic!("expected MissingRequiredField(branch), got {other:?}"),
    }
}

#[test]
fn test_from_content_accepts_minimal_valid() {
    // Only `task` and `branch` are required; every other field is optional
    // and defaults to empty / empty-vec per the frozen schema.
    let content = "\
task: minimal valid
branch: feature/min
";
    let snap = SnapshotV1::from_content(content).expect("minimal content must parse");
    assert_eq!(snap.task, "minimal valid");
    assert_eq!(snap.branch, "feature/min");
    assert_eq!(snap.worktree, "");
    assert_eq!(snap.pdca_phase, "");
    assert_eq!(snap.progress, "");
    assert_eq!(snap.next_action, "");
    assert!(snap.carryover.is_empty());
}
