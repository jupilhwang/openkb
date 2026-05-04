//! `ctx_stats` tests (Phase 6).
//!
//! Exercises:
//! * event counts by kind aggregate correctly across appended events,
//! * `snapshot_age_secs` is `None` when no snapshot has been recorded,
//! * response envelope passes the v1 ABI validator.

use serde_json::json;
use ulid::Ulid;

use super::{
    ctx_stats, empty_stores, test_origin, unwrap_data, validate, EnvelopeKind, EventStore,
    StatsPayload,
};
use crate::envelope::{wrap_evt, DEFAULT_INLINE_THRESHOLD};
use crate::event_log::{Event, EventKind};
use crate::memory_blocks::MemoryBlock;
use crate::snapshot::SNAPSHOT_LATEST_LABEL;

fn make_event(kind: EventKind, summary: &str) -> Event {
    let s = summary.to_string();
    let mut envelope = wrap_evt(
        test_origin(),
        "ctx_stats.test",
        json!({ "note": &s }),
        s.clone(),
        DEFAULT_INLINE_THRESHOLD,
    )
    .expect("wrap_evt must succeed for small inline payloads");
    envelope.payload.summary = s.clone();
    Event {
        id: Ulid::new(),
        kind,
        ts: chrono::Utc::now(),
        session: Ulid::new(),
        envelope,
        summary: s,
        tags: Vec::new(),
    }
}

fn seed_events(store: &EventStore, by_kind: &[(EventKind, usize)]) {
    for (kind, n) in by_kind {
        for i in 0..*n {
            store
                .append(&make_event(*kind, &format!("{}-{i}", kind.as_str())))
                .expect("append event");
        }
    }
}

#[test]
fn test_stats_counts_events_by_kind() {
    let (mem, events) = empty_stores();
    seed_events(
        &events,
        &[
            (EventKind::BeforeTool, 3),
            (EventKind::AfterTool, 5),
            (EventKind::Decision, 2),
        ],
    );

    let env = ctx_stats(&mem, &events, test_origin()).expect("ctx_stats must succeed");
    assert_eq!(env.kind, EnvelopeKind::Res);
    assert_eq!(env.intent, "ctx_stats");

    let payload: StatsPayload = unwrap_data(&env)
        .expect("payload deserializes")
        .expect("inline data present");
    assert_eq!(payload.total_events, 10);
    assert_eq!(
        payload.event_counts_by_kind.get("before_tool").copied(),
        Some(3)
    );
    assert_eq!(
        payload.event_counts_by_kind.get("after_tool").copied(),
        Some(5)
    );
    assert_eq!(
        payload.event_counts_by_kind.get("decision").copied(),
        Some(2)
    );
    assert_eq!(payload.memory_block_count, 0);
}

#[test]
fn test_stats_snapshot_age_none_when_missing() {
    let (mem, events) = empty_stores();
    let env = ctx_stats(&mem, &events, test_origin()).expect("ctx_stats must succeed");
    let payload: StatsPayload = unwrap_data(&env).unwrap().unwrap();
    assert!(
        payload.snapshot_age_secs.is_none(),
        "no snapshot → age must be None, got {:?}",
        payload.snapshot_age_secs
    );
}

#[test]
fn test_stats_snapshot_age_some_when_present() {
    let (mem, events) = empty_stores();
    let block = MemoryBlock {
        label: SNAPSHOT_LATEST_LABEL.into(),
        content: "task: t\nbranch: b\n".into(),
        importance: 1.0,
        tags: vec!["session-snapshot".into()],
        ..Default::default()
    };
    mem.set_block(&block).expect("seed snapshot");

    let env = ctx_stats(&mem, &events, test_origin()).expect("ctx_stats must succeed");
    let payload: StatsPayload = unwrap_data(&env).unwrap().unwrap();
    assert!(
        payload.snapshot_age_secs.is_some(),
        "fresh snapshot → age should be Some(..)"
    );
    // Fresh snapshot: age must fit in a reasonable window (test wall clock).
    let age = payload.snapshot_age_secs.unwrap();
    assert!(
        age < 60,
        "fresh snapshot age {age}s should be well under a minute"
    );
}

#[test]
fn test_stats_response_validates_against_abi() {
    let (mem, events) = empty_stores();
    seed_events(&events, &[(EventKind::AfterTool, 1)]);
    let env = ctx_stats(&mem, &events, test_origin()).expect("ctx_stats must succeed");

    validate(&env).expect("stats envelope must pass v1 ABI validation");
    let summary_chars = env.payload.summary.chars().count();
    assert!(
        summary_chars <= 120 && summary_chars > 0,
        "summary length {summary_chars} must be in 1..=120: {:?}",
        env.payload.summary
    );
    assert!(
        env.payload.summary.starts_with("ctx_stats:"),
        "summary must label itself for the router: {:?}",
        env.payload.summary
    );
}
