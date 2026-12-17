//! Phase 3 TDD tests for `ctx_resume`.
//!
//! Fixture convention: in-memory `MemoryBlockStore` + `EventStore` so the
//! suite is filesystem-free. Timestamps are explicit when `since` matters.

use chrono::{Duration, Utc};
use serde_json::json;
use ulid::Ulid;

use super::{ctx_resume, ResumeError, ResumePayload, ResumeRequest};
use crate::envelope::{
    unwrap_data, wrap_evt, Envelope, EnvelopeKind, Origin, DEFAULT_INLINE_THRESHOLD,
};
use crate::event_log::{Event, EventKind, EventStore};
use crate::memory_blocks::{MemoryBlock, MemoryBlockStore};
use crate::snapshot::SNAPSHOT_LATEST_LABEL;

// --- fixtures -------------------------------------------------------------

const SAMPLE_SNAPSHOT: &str = "\
task: phase-3 ctx_resume
branch: feature/openkb-context-mode-v1
worktree: /tmp/wt
pdca_phase: DO
progress: implementation in flight
next_action: ship ctx_resume module
";

fn origin() -> Origin {
    Origin {
        tool: "openkb".into(),
        agent: "ctx_resume".into(),
        project: None,
    }
}

fn empty_snapshot_store() -> MemoryBlockStore {
    MemoryBlockStore::in_memory().expect("in-memory memory block store")
}

fn snapshot_store_with(content: &str) -> MemoryBlockStore {
    let store = empty_snapshot_store();
    let mut block = MemoryBlock {
        label: SNAPSHOT_LATEST_LABEL.into(),
        content: content.into(),
        ..Default::default()
    };
    block.importance = 1.0;
    block.tags = vec!["session-snapshot".into()];
    store.set_block(&block).expect("seed snapshot block");
    store
}

fn make_event(kind: EventKind, summary: &str, tags: &[&str]) -> Event {
    let s = summary.to_string();
    let mut envelope = wrap_evt(
        origin(),
        "ctx_resume.test",
        json!({ "note": &s }),
        s.clone(),
        DEFAULT_INLINE_THRESHOLD,
    )
    .expect("wrap_evt must succeed for small inline payloads");
    envelope.payload.summary = s.clone();
    Event {
        id: Ulid::new(),
        kind,
        ts: Utc::now(),
        session: Ulid::new(),
        envelope,
        summary: s,
        tags: tags.iter().map(|s| (*s).to_string()).collect(),
    }
}

fn seed_events(store: &EventStore, n: usize) {
    for i in 0..n {
        let summary = format!("evt #{i}");
        store
            .append(&make_event(EventKind::AfterTool, &summary, &[]))
            .expect("append event");
    }
}

fn append_all(store: &EventStore, events: impl IntoIterator<Item = Event>) {
    for ev in events {
        store.append(&ev).expect("append");
    }
}

fn stores() -> (MemoryBlockStore, EventStore) {
    (
        empty_snapshot_store(),
        EventStore::in_memory().expect("event store"),
    )
}

fn default_request(k: usize) -> ResumeRequest {
    ResumeRequest {
        k,
        since: None,
        tags: Vec::new(),
        query: None,
    }
}

fn do_resume(
    req: ResumeRequest,
    snap: &MemoryBlockStore,
    events: &EventStore,
) -> (Envelope, ResumePayload) {
    let env = ctx_resume(req, snap, events, origin()).expect("ctx_resume must succeed");
    let payload = unwrap_data::<ResumePayload>(&env)
        .expect("payload deserialize")
        .expect("inline payload present");
    (env, payload)
}

// --- tests ----------------------------------------------------------------

#[test]
fn test_resume_with_snapshot_and_events_returns_envelope() {
    let snap = snapshot_store_with(SAMPLE_SNAPSHOT);
    let events = EventStore::in_memory().expect("event store");
    seed_events(&events, 3);

    let (env, payload) = do_resume(default_request(10), &snap, &events);
    assert_eq!(env.kind, EnvelopeKind::Res);
    assert_eq!(env.intent, "ctx_resume");
    let snap_ref = payload.snapshot.as_ref().expect("snapshot surfaces");
    assert_eq!(snap_ref.task, "phase-3 ctx_resume");
    assert_eq!(snap_ref.pdca_phase, "DO");
    assert_eq!(snap_ref.next_action, "ship ctx_resume module");
    assert_eq!(payload.events.len(), 3);
    assert!(
        payload.caveman_summary.contains("3 evts"),
        "summary={:?}",
        payload.caveman_summary
    );
}

#[test]
fn test_resume_from_snapshot_only() {
    let snap = snapshot_store_with(SAMPLE_SNAPSHOT);
    let events = EventStore::in_memory().expect("event store");
    let (_env, payload) = do_resume(default_request(10), &snap, &events);
    assert!(payload.events.is_empty());
    assert!(payload.snapshot.is_some());
    assert!(
        payload.caveman_summary.contains("0 evts"),
        "summary={:?}",
        payload.caveman_summary
    );
}

#[test]
fn test_resume_from_events_only() {
    let (snap, events) = stores();
    seed_events(&events, 5);
    let (_env, payload) = do_resume(default_request(10), &snap, &events);
    assert!(payload.snapshot.is_none());
    assert_eq!(payload.events.len(), 5);
    assert!(
        payload.caveman_summary.starts_with("resume: no snapshot"),
        "summary={:?}",
        payload.caveman_summary
    );
}

#[test]
fn test_resume_respects_k() {
    let (snap, events) = stores();
    seed_events(&events, 20);
    let (_env, payload) = do_resume(default_request(3), &snap, &events);
    assert_eq!(payload.events.len(), 3);
}

#[test]
fn test_resume_respects_since() {
    let (snap, events) = stores();
    let with_ts = |mut ev: Event, ts| {
        ev.ts = ts;
        ev
    };
    append_all(
        &events,
        [
            with_ts(
                make_event(EventKind::BeforeTool, "old-1", &[]),
                Utc::now() - Duration::days(2),
            ),
            with_ts(
                make_event(EventKind::BeforeTool, "old-2", &[]),
                Utc::now() - Duration::days(2) + Duration::minutes(1),
            ),
            make_event(EventKind::AfterTool, "recent-1", &[]),
            make_event(EventKind::AfterTool, "recent-2", &[]),
        ],
    );

    let req = ResumeRequest {
        k: 10,
        since: Some(Utc::now() - Duration::hours(1)),
        tags: Vec::new(),
        query: None,
    };
    let (_env, payload) = do_resume(req, &snap, &events);
    assert_eq!(payload.events.len(), 2, "since must drop old events");
    let seen: Vec<&str> = payload.events.iter().map(|e| e.summary.as_str()).collect();
    assert!(seen.contains(&"recent-1"), "seen={seen:?}");
    assert!(seen.contains(&"recent-2"), "seen={seen:?}");
}

#[test]
fn test_resume_tag_filter_and_semantics() {
    let (snap, events) = stores();
    append_all(
        &events,
        [
            make_event(EventKind::Decision, "a-only", &["a"]),
            make_event(EventKind::Decision, "a-and-b", &["a", "b"]),
            make_event(EventKind::Decision, "b-only", &["b"]),
        ],
    );
    let req = ResumeRequest {
        k: 10,
        since: None,
        tags: vec!["a".into(), "b".into()],
        query: None,
    };
    let (_env, payload) = do_resume(req, &snap, &events);
    assert_eq!(payload.events.len(), 1, "AND must keep only a-and-b");
    assert_eq!(payload.events[0].summary, "a-and-b");
}

#[test]
fn test_resume_query_uses_fts5_search() {
    let (snap, events) = stores();
    append_all(
        &events,
        [
            make_event(EventKind::Error, "foo database timeout", &[]),
            make_event(EventKind::AfterTool, "bar file created", &[]),
            make_event(EventKind::Decision, "baz clicked button", &[]),
        ],
    );
    let req = ResumeRequest {
        k: 10,
        since: None,
        tags: Vec::new(),
        query: Some("foo".into()),
    };
    let (_env, payload) = do_resume(req, &snap, &events);
    assert_eq!(payload.events.len(), 1);
    assert!(payload.events[0].summary.contains("foo"));
}

#[test]
fn test_resume_caveman_summary_under_120_chars() {
    let big_task = "a".repeat(300);
    let big_next = "z".repeat(300);
    let content = format!(
        "task: {big_task}\nbranch: feature/x\nworktree: /tmp/wt\n\
         pdca_phase: DO\nprogress: ongoing\nnext_action: {big_next}\n"
    );
    let snap = snapshot_store_with(&content);
    let events = EventStore::in_memory().expect("event store");
    let (env, payload) = do_resume(default_request(10), &snap, &events);
    let env_chars = env.payload.summary.chars().count();
    assert!(env_chars <= 120, "envelope summary {env_chars} chars > 120");
    let payload_chars = payload.caveman_summary.chars().count();
    assert!(
        payload_chars <= 120,
        "payload summary {payload_chars} > 120"
    );
    assert!(!payload.caveman_summary.is_empty());
}

#[test]
fn test_resume_invalid_k_rejected() {
    let (snap, events) = stores();
    for bad_k in [0usize, 101] {
        let req = ResumeRequest {
            k: bad_k,
            since: None,
            tags: Vec::new(),
            query: None,
        };
        let err = ctx_resume(req, &snap, &events, origin())
            .expect_err(&format!("k={bad_k} must be rejected"));
        assert!(
            matches!(err, ResumeError::InvalidRequest(_)),
            "k={bad_k}: got {err:?}"
        );
    }
}
