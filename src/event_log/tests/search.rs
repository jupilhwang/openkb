//! Search tests — BM25 ranked search and empty-query fast path.

use super::make_event;
use crate::event_log::types::EventKind;
use crate::event_log::EventStore;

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
