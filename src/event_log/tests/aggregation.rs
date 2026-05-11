//! Aggregation tests — `count_by_kind` and `recent` ordering/filter behavior.

use chrono::Utc;

use super::make_event;
use crate::event_log::types::EventKind;
use crate::event_log::EventStore;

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
