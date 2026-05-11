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

use std::path::Path;
use std::time::Duration;

use chrono::DateTime;
use rusqlite::Connection;
use ulid::Ulid;

use crate::envelope::Envelope;

use super::schema;
use super::types::{Event, EventKind, EventLogError, Result};

mod integrity;
mod read;
mod write;

/// How long SQLite should wait on a contended lock before returning
/// `SQLITE_BUSY`. Applied to both file-backed and in-memory connections to
/// keep behaviour consistent; the in-memory case is a no-op in practice but
/// avoids a divergence between the two open paths.
const BUSY_TIMEOUT: Duration = Duration::from_secs(5);

/// SQLite + FTS5 backed event log.
pub struct EventStore {
    /// Connection is `pub(in crate::event_log::store)` so the sibling
    /// submodules under `store/` (`read.rs`, `write.rs`, `integrity.rs`)
    /// can share `&self.conn` directly without a getter, while keeping the
    /// raw `Connection` invisible to the rest of the crate.
    pub(in crate::event_log::store) conn: Connection,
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
}

/// Deserialize one row of the canonical `SELECT ... FROM event_log` shape.
///
/// Column order matches every query in this module so the reader stays
/// in one place.
pub(super) fn row_to_event(row: &rusqlite::Row<'_>) -> Result<Event> {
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
