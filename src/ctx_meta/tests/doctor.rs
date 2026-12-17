//! `ctx_doctor` tests (Phase 6).
//!
//! Exercises:
//! * Green verdict when stores are reachable and a snapshot is present,
//! * Yellow verdict when the snapshot is missing,
//! * Response envelope passes the v1 ABI validator.

use super::{
    ctx_doctor, empty_stores, test_origin, unwrap_data, validate, DoctorHealth, DoctorPayload,
    EnvelopeKind,
};
use crate::memory_blocks::MemoryBlock;
use crate::snapshot::SNAPSHOT_LATEST_LABEL;

const SAMPLE_SNAPSHOT: &str = "\
task: phase-6 ctx_meta
branch: feature/openkb-context-mode-v1
worktree: /tmp/wt
pdca_phase: DO
progress: tests green
next_action: run clippy
";

fn seed_snapshot(store: &crate::memory_blocks::MemoryBlockStore) {
    let block = MemoryBlock {
        label: SNAPSHOT_LATEST_LABEL.into(),
        content: SAMPLE_SNAPSHOT.into(),
        importance: 1.0,
        tags: vec!["session-snapshot".into()],
        ..Default::default()
    };
    store.set_block(&block).expect("seed snapshot block");
}

#[test]
fn test_doctor_reports_green_when_snapshot_present() {
    let (mem, events) = empty_stores();
    seed_snapshot(&mem);

    let env = ctx_doctor(&mem, &events, test_origin()).expect("ctx_doctor must succeed");
    assert_eq!(env.kind, EnvelopeKind::Res);
    assert_eq!(env.intent, "ctx_doctor");

    let payload: DoctorPayload = unwrap_data(&env)
        .expect("payload deserializes")
        .expect("inline data present");
    assert_eq!(
        payload.health,
        DoctorHealth::Green,
        "issues={:?}",
        payload.issues
    );
    assert!(payload.snapshot_present, "snapshot should be present");
    assert!(
        payload.issues.is_empty(),
        "green health must carry no issues, got {:?}",
        payload.issues
    );
}

#[test]
fn test_doctor_reports_yellow_when_snapshot_missing() {
    let (mem, events) = empty_stores();
    // No snapshot seeded — snapshot_present should be false → Yellow.
    let env = ctx_doctor(&mem, &events, test_origin()).expect("ctx_doctor must succeed");
    let payload: DoctorPayload = unwrap_data(&env).unwrap().unwrap();
    assert_eq!(payload.health, DoctorHealth::Yellow);
    assert!(!payload.snapshot_present);
    assert!(
        !payload.issues.is_empty(),
        "yellow health must surface at least one issue"
    );
    assert!(
        payload
            .issues
            .iter()
            .any(|i| i.message.to_lowercase().contains("snapshot")),
        "issue list should mention 'snapshot', got {:?}",
        payload.issues
    );
}

#[test]
fn test_doctor_response_validates_against_abi() {
    let (mem, events) = empty_stores();
    seed_snapshot(&mem);
    let env = ctx_doctor(&mem, &events, test_origin()).expect("ctx_doctor must succeed");
    validate(&env).expect("doctor envelope must pass v1 ABI validation");

    let summary_chars = env.payload.summary.chars().count();
    assert!(
        summary_chars <= 120 && summary_chars > 0,
        "summary length {summary_chars} must be in 1..=120: {:?}",
        env.payload.summary
    );
    assert!(
        env.payload.summary.starts_with("ctx_doctor:"),
        "summary must label itself for the router: {:?}",
        env.payload.summary
    );
}

#[test]
fn test_doctor_reports_red_on_fts_integrity_failure() {
    let (mem, events) = empty_stores();
    seed_snapshot(&mem);

    // Corrupt the FTS5 index by dropping the virtual table.
    events.corrupt_fts_for_test();

    let env = ctx_doctor(&mem, &events, test_origin()).expect("ctx_doctor must succeed");
    let payload: DoctorPayload = unwrap_data(&env).unwrap().unwrap();

    assert_eq!(
        payload.health,
        DoctorHealth::Red,
        "FTS5 corruption must produce Red health, got issues={:?}",
        payload.issues
    );
    assert!(
        payload
            .issues
            .iter()
            .any(|i| i.severity == "critical" && i.message.to_lowercase().contains("fts5")),
        "must surface a critical FTS5 issue, got {:?}",
        payload.issues
    );
}
