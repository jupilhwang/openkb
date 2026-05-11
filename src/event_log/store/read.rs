//! Read path for [`EventStore`] — `get`, `search`, `recent`, `count_by_kind`.

use std::collections::HashMap;

use chrono::{DateTime, Utc};
use rusqlite::params;
use ulid::Ulid;

use super::{row_to_event, EventStore};
use crate::event_log::types::{Event, EventHit, EventKind, EventLogError, Result};

impl EventStore {
    /// Fetch an event by ULID. Returns `Ok(None)` when absent.
    pub fn get(&self, id: Ulid) -> Result<Option<Event>> {
        let id_str = id.to_string();
        let mut stmt = self.conn.prepare_cached(
            "SELECT id, kind, ts, session_id, envelope_json, summary, tags_json \
             FROM event_log WHERE id = ?1",
        )?;
        let mut rows = stmt.query(params![id_str])?;
        match rows.next()? {
            Some(row) => Ok(Some(row_to_event(row)?)),
            None => Ok(None),
        }
    }

    /// BM25-ranked full-text search over `summary + tags`.
    ///
    /// Empty / whitespace-only queries return `Ok(vec![])` without touching
    /// FTS5 (which would reject them as malformed MATCH expressions).
    pub fn search(&self, query: &str, limit: usize) -> Result<Vec<EventHit>> {
        if query.trim().is_empty() {
            return Ok(Vec::new());
        }

        let mut stmt = self.conn.prepare_cached(
            "SELECT e.id, e.kind, e.ts, e.session_id, e.envelope_json, \
                    e.summary, e.tags_json, bm25(event_log_fts) AS rank \
             FROM event_log_fts \
             JOIN event_log e ON e.rowid = event_log_fts.rowid \
             WHERE event_log_fts MATCH ?1 \
             ORDER BY bm25(event_log_fts) \
             LIMIT ?2",
        )?;

        // O1: safe limit cast — saturating to i64::MAX avoids wrap on 64-bit
        // targets where usize > i64::MAX.
        let limit_i64 = i64::try_from(limit).unwrap_or(i64::MAX);
        let mut rows = stmt.query(params![query, limit_i64])?;
        let mut hits = Vec::new();
        while let Some(row) = rows.next()? {
            let event = row_to_event(row)?;
            let rank: f64 = row.get(7)?;
            hits.push(EventHit { event, rank });
        }
        Ok(hits)
    }

    /// Fetch the most recent events in descending `ts` order, optionally
    /// filtered to rows with `ts >= since`.
    ///
    /// Uses `prepare_cached` so the hot path on resume (`ctx_resume`)
    /// avoids re-compiling the query each call. Returns an empty `Vec`
    /// when the log is empty or nothing matches the filter.
    ///
    /// NOTE: `ts` is stored as an RFC3339 string via
    /// [`chrono::DateTime::to_rfc3339`]. For UTC timestamps produced by
    /// `to_rfc3339` the lexical ordering matches the temporal ordering,
    /// so a plain string `>=` compare is sound for the `since` filter.
    pub fn recent(&self, limit: usize, since: Option<DateTime<Utc>>) -> Result<Vec<Event>> {
        // O1: safe limit cast — saturating to i64::MAX avoids wrap on 64-bit
        // targets where usize > i64::MAX.
        let limit_i64 = i64::try_from(limit).unwrap_or(i64::MAX);
        match since {
            Some(ts) => {
                let ts_str = ts.to_rfc3339();
                let mut stmt = self.conn.prepare_cached(
                    "SELECT id, kind, ts, session_id, envelope_json, summary, tags_json \
                     FROM event_log \
                     WHERE ts >= ?1 \
                     ORDER BY ts DESC \
                     LIMIT ?2",
                )?;
                let rows = stmt.query(params![ts_str, limit_i64])?;
                collect_events(rows)
            }
            None => {
                let mut stmt = self.conn.prepare_cached(
                    "SELECT id, kind, ts, session_id, envelope_json, summary, tags_json \
                     FROM event_log \
                     ORDER BY ts DESC \
                     LIMIT ?1",
                )?;
                let rows = stmt.query(params![limit_i64])?;
                collect_events(rows)
            }
        }
    }

    /// Count rows grouped by `kind`.
    pub fn count_by_kind(&self) -> Result<HashMap<EventKind, u64>> {
        let mut stmt = self
            .conn
            .prepare_cached("SELECT kind, COUNT(*) FROM event_log GROUP BY kind")?;
        let mut rows = stmt.query([])?;
        let mut map = HashMap::new();
        while let Some(row) = rows.next()? {
            let kind_str: String = row.get(0)?;
            let n: i64 = row.get(1)?;
            let kind =
                EventKind::parse(&kind_str).ok_or_else(|| EventLogError::UnknownKind(kind_str))?;
            map.insert(kind, n as u64);
        }
        Ok(map)
    }
}

// O3: de-duplicate row-collection logic into a shared helper.
fn collect_events(mut rows: rusqlite::Rows<'_>) -> Result<Vec<Event>> {
    let mut events = Vec::new();
    while let Some(row) = rows.next()? {
        events.push(row_to_event(row)?);
    }
    Ok(events)
}
