//! Phase 2 TDD tests for the event log.
//!
//! Covers: kind serde round-trip, append/get, FTS trigger sync (insert+delete),
//! BM25 ranked search, empty-query fast path, count aggregation, duplicate
//! rejection, and envelope validation enforcement.
//!
//! All tests use `Connection::open_in_memory()` via `EventStore::in_memory()`
//! so the suite runs without filesystem side-effects.

use chrono::Utc;
use ulid::Ulid;

use crate::envelope::{wrap_evt, Envelope, Origin, DEFAULT_INLINE_THRESHOLD};

use super::types::{Event, EventKind, EventLogError};
use super::EventStore;

// ---------------------------------------------------------------------------
// Fixtures
// ---------------------------------------------------------------------------

fn origin() -> Origin {
    Origin {
        tool: "event_log_tests".to_string(),
        agent: "dev".to_string(),
        project: None,
    }
}

fn make_envelope(summary_hint: &str) -> Envelope {
    let data = serde_json::json!({ "note": summary_hint });
    let mut env = wrap_evt(
        origin(),
        "event_log.test",
        data,
        summary_hint.to_string(),
        DEFAULT_INLINE_THRESHOLD,
    )
    .expect("wrap_evt must succeed for small inline payloads");
    env.payload.summary = summary_hint.to_string();
    env
}

fn make_event(kind: EventKind, summary: &str, tags: &[&str]) -> Event {
    Event {
        id: Ulid::new(),
        kind,
        ts: Utc::now(),
        session: Ulid::new(),
        envelope: make_envelope(summary),
        summary: summary.to_string(),
        tags: tags.iter().map(|s| (*s).to_string()).collect(),
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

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
fn append_inserts_into_fts_via_trigger() {
    let store = EventStore::in_memory().expect("in-memory store");
    assert_eq!(store.fts_row_count().unwrap(), 0, "FTS starts empty");

    store
        .append(&make_event(
            EventKind::BeforeTool,
            "tool call about to fire",
            &["tool"],
        ))
        .expect("append");
    store
        .append(&make_event(
            EventKind::AfterTool,
            "tool call completed",
            &["tool"],
        ))
        .expect("append");

    assert_eq!(
        store.fts_row_count().unwrap(),
        2,
        "insert trigger must mirror every event_log row into event_log_fts"
    );
}

#[test]
fn search_returns_bm25_ranked_hits() {
    let store = EventStore::in_memory().expect("in-memory store");
    let login = make_event(EventKind::Error, "login failed database timeout", &["auth"]);
    let file = make_event(EventKind::AfterTool, "file created on disk", &["io"]);
    let click = make_event(EventKind::Decision, "user clicked button", &["ui"]);

    store.append(&login).expect("append login");
    store.append(&file).expect("append file");
    store.append(&click).expect("append click");

    let hits = store.search("login", 10).expect("search");
    assert!(!hits.is_empty(), "search must return at least one hit");
    assert_eq!(
        hits[0].event.id, login.id,
        "best match must be the login event"
    );
    for hit in &hits {
        assert_ne!(hit.event.id, click.id, "unrelated event must not match");
        assert_ne!(hit.event.id, file.id, "unrelated event must not match");
    }
}

#[test]
fn search_empty_query_returns_empty() {
    let store = EventStore::in_memory().expect("in-memory store");
    store
        .append(&make_event(EventKind::Compact, "context compaction", &[]))
        .expect("append");

    assert!(store.search("", 10).expect("search").is_empty());
    assert!(store.search("   ", 10).expect("search").is_empty());
}

#[test]
fn count_by_kind_aggregates_correctly() {
    let store = EventStore::in_memory().expect("in-memory store");
    let plan = [
        (EventKind::SessionStart, 1),
        (EventKind::BeforeTool, 3),
        (EventKind::AfterTool, 3),
        (EventKind::Compact, 2),
        (EventKind::Error, 1),
        (EventKind::Decision, 4),
    ];
    for (kind, n) in plan {
        for i in 0..n {
            let summary = format!("{} #{i}", kind.as_str());
            store
                .append(&make_event(kind, &summary, &[]))
                .expect("append");
        }
    }

    let counts = store.count_by_kind().expect("count_by_kind");
    for (kind, n) in plan {
        assert_eq!(
            counts.get(&kind).copied().unwrap_or(0),
            n as u64,
            "count mismatch for {kind:?}"
        );
    }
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
fn delete_event_removes_from_fts() {
    let store = EventStore::in_memory().expect("in-memory store");
    let event = make_event(EventKind::Decision, "picked option A", &["choice"]);
    store.append(&event).expect("append");
    assert_eq!(store.fts_row_count().unwrap(), 1);

    let affected = store.delete_for_test(event.id).expect("delete");
    assert_eq!(affected, 1, "exactly one row deleted");

    assert_eq!(
        store.fts_row_count().unwrap(),
        0,
        "delete trigger must drop the row from event_log_fts"
    );
    let hits = store.search("picked", 10).expect("search");
    assert!(hits.is_empty(), "search must not return deleted events");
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

#[test]
fn test_event_log_recent_returns_desc_order_with_limit_and_since() {
    // Seed 5 events with explicit, ordered timestamps (`base - (4-i)min`),
    // so `events[4]` is the newest and `events[0]` is the oldest.
    use chrono::Duration;

    let store = EventStore::in_memory().expect("in-memory store");
    let base = Utc::now();
    let mut events = Vec::new();
    for i in 0..5_i64 {
        let summary = format!("recent-evt-{i}");
        let mut ev = make_event(EventKind::AfterTool, &summary, &[]);
        ev.ts = base - Duration::minutes(4 - i);
        store.append(&ev).expect("append");
        events.push(ev);
    }

    // recent(3, None) → three newest in DESC order.
    let top = store.recent(3, None).expect("recent top-3");
    assert_eq!(top.len(), 3, "limit must be honoured");
    assert_eq!(top[0].id, events[4].id, "newest first");
    assert_eq!(top[1].id, events[3].id);
    assert_eq!(top[2].id, events[2].id);

    // recent(10, Some(ts_of_3rd)) → events[2..=4] (3 rows, all ts ≥ ts_of_3rd).
    let third_ts = events[2].ts;
    let since_filtered = store
        .recent(10, Some(third_ts))
        .expect("recent with since filter");
    assert_eq!(
        since_filtered.len(),
        3,
        "only events with ts >= since should survive"
    );
    for ev in &since_filtered {
        assert!(
            ev.ts >= third_ts,
            "event at {:?} violates since={:?}",
            ev.ts,
            third_ts
        );
    }
    assert_eq!(since_filtered[0].id, events[4].id, "DESC order preserved");
    assert_eq!(since_filtered[1].id, events[3].id);
    assert_eq!(since_filtered[2].id, events[2].id);
}

#[test]
fn test_check_fts_integrity_passes_on_healthy_store() {
    let store = EventStore::in_memory().expect("in-memory store");
    store
        .append(&make_event(
            EventKind::Decision,
            "integrity check baseline",
            &["test"],
        ))
        .expect("append");

    // A healthy store must pass the FTS5 integrity check.
    store
        .check_fts_integrity()
        .expect("FTS5 integrity check must pass on a healthy store");
}
