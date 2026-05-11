//! Write path for [`EventStore`] — `append`.

use rusqlite::{params, ErrorCode};

use super::EventStore;
use crate::envelope;
use crate::event_log::types::{Event, EventLogError, Result};

impl EventStore {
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
}
