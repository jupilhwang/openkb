//! Integrity tests — FTS5 trigger sync (insert + delete) and `check_fts_integrity`.

use super::make_event;
use crate::event_log::types::EventKind;
use crate::event_log::EventStore;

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
