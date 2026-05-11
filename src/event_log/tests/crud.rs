//! CRUD tests — kind serde round-trip, append/get, duplicate detection,
//! envelope validation, summary mismatch.

use ulid::Ulid;

use super::make_event;
use crate::event_log::types::{EventKind, EventLogError};
use crate::event_log::EventStore;

#[test]
fn event_kind_serde_roundtrip() {
    let all = [
        EventKind::SessionStart,
        EventKind::BeforeTool,
        EventKind::AfterTool,
        EventKind::Compact,
        EventKind::Error,
        EventKind::Decision,
    ];
    for kind in all {
        let as_json = serde_json::to_string(&kind).expect("serialize kind");
        let back: EventKind = serde_json::from_str(&as_json).expect("deserialize kind");
        assert_eq!(back, kind, "round-trip mismatch for {kind:?}");

        let as_str = kind.as_str();
        let parsed = EventKind::parse(as_str).expect("parse kind string");
        assert_eq!(parsed, kind, "string round-trip mismatch for {kind:?}");
    }
    assert_eq!(EventKind::parse("no_such_kind"), None);
}

#[test]
fn append_then_get_returns_event() {
    let store = EventStore::in_memory().expect("in-memory store");
    let event = make_event(EventKind::SessionStart, "session opened", &["boot"]);
    store.append(&event).expect("append");

    let got = store
        .get(event.id)
        .expect("get")
        .expect("event must be present");

    assert_eq!(got.id, event.id);
    assert_eq!(got.kind, event.kind);
    assert_eq!(got.summary, event.summary);
    assert_eq!(got.session, event.session);
    assert_eq!(got.tags, event.tags);
    assert_eq!(got.envelope, event.envelope);
}

#[test]
fn get_missing_returns_none() {
    let store = EventStore::in_memory().expect("in-memory store");
    let missing = store.get(Ulid::new()).expect("get");
    assert!(missing.is_none());
}

#[test]
fn append_rejects_duplicate_id() {
    let store = EventStore::in_memory().expect("in-memory store");
    let event = make_event(EventKind::SessionStart, "unique", &[]);
    store.append(&event).expect("first append");

    let err = store
        .append(&event)
        .expect_err("second append must fail on duplicate id");
    match err {
        EventLogError::Duplicate(id) => assert_eq!(id, event.id),
        other => panic!("expected Duplicate, got {other:?}"),
    }
}

#[test]
fn envelope_validation_enforced_on_append() {
    let store = EventStore::in_memory().expect("in-memory store");
    let mut event = make_event(EventKind::Error, "bad", &[]);
    // Corrupt the envelope version so validate() rejects it.
    event.envelope.v = "2".to_string();

    let err = store
        .append(&event)
        .expect_err("append must reject an invalid envelope");
    assert!(matches!(err, EventLogError::InvalidEnvelope(_)));

    // The row must NOT have been written.
    let got = store.get(event.id).expect("get");
    assert!(
        got.is_none(),
        "no row must be inserted when validation fails"
    );
    let counts = store.count_by_kind().expect("count_by_kind");
    assert!(counts.values().all(|n| *n == 0));
}

#[test]
fn test_append_rejects_summary_mismatch() {
    // `Event::summary` feeds FTS5 indexing; `envelope.payload.summary` is
    // what replay surfaces. If they diverge, search hits point at text the
    // envelope cannot produce — the store MUST refuse to index such rows.
    let store = EventStore::in_memory().expect("in-memory store");
    let mut event = make_event(EventKind::Decision, "canonical summary", &["tag"]);
    // Diverge: row summary != envelope.payload.summary.
    event.summary = "DIVERGENT row summary".to_string();

    let err = store
        .append(&event)
        .expect_err("append must reject mismatched summaries");
    match err {
        EventLogError::SummaryMismatch { row, envelope } => {
            assert_eq!(row, "DIVERGENT row summary");
            assert_eq!(envelope, "canonical summary");
        }
        other => panic!("expected SummaryMismatch, got {other:?}"),
    }

    // No row, no FTS entry, no side-effect visible to readers.
    assert!(
        store.get(event.id).expect("get").is_none(),
        "mismatched event must not be inserted"
    );
    assert_eq!(
        store.fts_row_count().expect("fts count"),
        0,
        "mismatched event must not reach FTS"
    );
}
