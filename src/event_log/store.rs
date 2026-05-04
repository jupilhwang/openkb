//! `EventStore` — append-only event log with FTS5 BM25 search.
//!
//! Public surface:
//! * [`EventStore::in_memory`] — fresh in-memory DB, schema applied (tests).
//! * [`EventStore::open`] — open or create a file-backed DB, schema applied.
//! * [`EventStore::append`] — validate + insert an event; FTS stays in sync
//!   via the DDL-defined trigger.
//! * [`EventStore::get`] — fetch by ULID.
//! * [`EventStore::search`] — BM25 ranked full-text search over `summary + tags`.
//! * [`EventStore::count_by_kind`] — aggregate event counts.

use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;

use chrono::{DateTime, Utc};
use rusqlite::{params, Connection, ErrorCode};
use ulid::Ulid;

use crate::envelope::{self, Envelope};

use super::schema;
use super::types::{Event, EventHit, EventKind, EventLogError, Result};

/// How long SQLite should wait on a contended lock before returning
/// `SQLITE_BUSY`. Applied to both file-backed and in-memory connections to
/// keep behaviour consistent; the in-memory case is a no-op in practice but
/// avoids a divergence between the two open paths.
const BUSY_TIMEOUT: Duration = Duration::from_secs(5);

/// SQLite + FTS5 backed event log.
pub struct EventStore {
    conn: Connection,
}

impl EventStore {
    /// Open or create a file-backed event log. Applies the schema.
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        let conn = Connection::open(path)?;
        conn.busy_timeout(BUSY_TIMEOUT)?;
        conn.execute_batch("PRAGMA journal_mode=WAL;")?;
        schema::init(&conn)?;
        Ok(Self { conn })
    }

    /// Create an in-memory event log (primarily for tests).
    pub fn in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        conn.busy_timeout(BUSY_TIMEOUT)?;
        schema::init(&conn)?;
        Ok(Self { conn })
    }

    /// Append an event.
    ///
    /// Contract:
    /// * The envelope must pass [`crate::envelope::validate`] — otherwise the
    ///   row is not inserted and [`EventLogError::InvalidEnvelope`] is returned.
    /// * `event.summary` must equal `event.envelope.payload.summary` —
    ///   otherwise [`EventLogError::SummaryMismatch`] is returned. The row
    ///   summary feeds FTS5 indexing; the envelope summary is what replay
    ///   surfaces. Divergence would let search match text the envelope cannot
    ///   reproduce.
    /// * Duplicate ULIDs are rejected with [`EventLogError::Duplicate`].
    pub fn append(&self, event: &Event) -> Result<()> {
        envelope::validate(&event.envelope).map_err(EventLogError::InvalidEnvelope)?;

        if event.summary != event.envelope.payload.summary {
            return Err(EventLogError::SummaryMismatch {
                row: event.summary.clone(),
                envelope: event.envelope.payload.summary.clone(),
            });
        }

        let id_str = event.id.to_string();
        let kind_str = event.kind.as_str();
        let ts_str = event.ts.to_rfc3339();
        let session_str = event.session.to_string();
        let envelope_json = serde_json::to_string(&event.envelope)?;
        let tags_json = serde_json::to_string(&event.tags)?;

        // prepare_cached: reuse the compiled INSERT across appends (reduces
        // SQLite prepare overhead on the write hot path). The cache key is
        // the SQL text, so the string literal must stay stable.
        let mut stmt = self.conn.prepare_cached(
            "INSERT INTO event_log \
             (id, kind, ts, session_id, envelope_json, summary, tags_json) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        )?;
        let result = stmt.execute(params![
            id_str,
            kind_str,
            ts_str,
            session_str,
            envelope_json,
            event.summary,
            tags_json,
        ]);

        match result {
            Ok(_) => Ok(()),
            Err(rusqlite::Error::SqliteFailure(e, _))
                if e.code == ErrorCode::ConstraintViolation =>
            {
                Err(EventLogError::Duplicate(event.id))
            }
            Err(e) => Err(EventLogError::Db(e)),
        }
    }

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

        let mut rows = stmt.query(params![query, limit as i64])?;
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
        let limit_i64 = limit as i64;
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
                let mut rows = stmt.query(params![ts_str, limit_i64])?;
                let mut events = Vec::new();
                while let Some(row) = rows.next()? {
                    events.push(row_to_event(row)?);
                }
                Ok(events)
            }
            None => {
                let mut stmt = self.conn.prepare_cached(
                    "SELECT id, kind, ts, session_id, envelope_json, summary, tags_json \
                     FROM event_log \
                     ORDER BY ts DESC \
                     LIMIT ?1",
                )?;
                let mut rows = stmt.query(params![limit_i64])?;
                let mut events = Vec::new();
                while let Some(row) = rows.next()? {
                    events.push(row_to_event(row)?);
                }
                Ok(events)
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

    /// Run the FTS5 built-in integrity check.
    ///
    /// Executes `INSERT INTO event_log_fts(event_log_fts) VALUES('integrity-check')`
    /// which verifies that the FTS5 index is internally consistent. Returns
    /// `Ok(())` when the index is healthy, or an error when corruption is
    /// detected.
    pub fn check_fts_integrity(&self) -> Result<()> {
        self.conn
            .execute_batch("INSERT INTO event_log_fts(event_log_fts) VALUES('integrity-check')")?;
        Ok(())
    }

    /// Corrupt the FTS5 index for testing purposes. Drops the FTS5 virtual
    /// table so that `check_fts_integrity` will fail.
    #[cfg(test)]
    pub fn corrupt_fts_for_test(&self) {
        self.conn
            .execute_batch("DROP TABLE IF EXISTS event_log_fts")
            .expect("drop FTS5 table for test corruption");
    }

    /// Raw-delete helper used only by tests to exercise the FTS5 DELETE
    /// trigger. Not part of the public API surface.
    #[cfg(test)]
    pub(super) fn delete_for_test(&self, id: Ulid) -> Result<usize> {
        let n = self.conn.execute(
            "DELETE FROM event_log WHERE id = ?1",
            params![id.to_string()],
        )?;
        Ok(n)
    }

    /// Raw FTS5 row-count helper used only by tests to prove trigger behavior.
    #[cfg(test)]
    pub(super) fn fts_row_count(&self) -> Result<u64> {
        let n: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM event_log_fts", [], |row| row.get(0))?;
        Ok(n as u64)
    }
}

/// Deserialize one row of the canonical `SELECT ... FROM event_log` shape.
///
/// Column order matches every query in this module so the reader stays
/// in one place.
fn row_to_event(row: &rusqlite::Row<'_>) -> Result<Event> {
    let id_str: String = row.get(0)?;
    let kind_str: String = row.get(1)?;
    let ts_str: String = row.get(2)?;
    let session_str: String = row.get(3)?;
    let envelope_json: String = row.get(4)?;
    let summary: String = row.get(5)?;
    let tags_json: String = row.get(6)?;

    let id = Ulid::from_string(&id_str).map_err(|_| EventLogError::InvalidUlid {
        column: "id",
        value: id_str,
    })?;
    let session = Ulid::from_string(&session_str).map_err(|_| EventLogError::InvalidUlid {
        column: "session_id",
        value: session_str,
    })?;
    let kind = EventKind::parse(&kind_str).ok_or(EventLogError::UnknownKind(kind_str))?;
    let ts = DateTime::parse_from_rfc3339(&ts_str)
        .map_err(|e| EventLogError::InvalidTimestamp(e.to_string()))?
        .with_timezone(&chrono::Utc);
    let envelope: Envelope = serde_json::from_str(&envelope_json)?;
    let tags: Vec<String> = serde_json::from_str(&tags_json)?;

    Ok(Event {
        id,
        kind,
        ts,
        session,
        envelope,
        summary,
        tags,
    })
}
