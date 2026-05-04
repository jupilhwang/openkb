//! # event_log schema
//!
//! **Append-only invariant**: the `event_log` table supports INSERT and
//! DELETE only. There is no UPDATE path. FTS5 triggers maintain
//! `event_log_fts` on INSERT and DELETE. If a future phase introduces
//! mutable events, an UPDATE trigger MUST be added and existing consumers
//! must be audited for FTS staleness.
//!
//! **Contentless FTS5** (`content=''`): chosen over external-content mode
//! because the external-content variant requires FTS column names to match
//! content table column names; `tags` FTS column vs `tags_json` table
//! column are intentionally different (JSON array vs FTS tokens). Costs
//! duplicate text storage; acceptable for MVP.
//!
//! SQL schema for the event log (Phase 2).
//!
//! Two concerns live here, intentionally kept in a single file so the
//! relationship between `event_log` and its FTS5 shadow is easy to audit:
//!
//! * The base `event_log` table + two secondary indexes (`kind_ts`, `session`).
//! * The FTS5 virtual table `event_log_fts` (contentless, tracks
//!   `event_log.rowid`) and the INSERT/DELETE triggers that keep it in sync.
//!
//! ### Deviation from the Phase 2 brief
//!
//! The brief specified `content='event_log'` (external content) with the FTS5
//! column `tags` mapped from `event_log.tags_json`. External-content FTS5
//! requires the column names to match between the FTS5 table and its content
//! table, so that configuration is self-inconsistent (`tags` vs `tags_json`)
//! and every non-MATCH read raises `no such column: T.tags`. The minimal,
//! intent-preserving fix is `content=''` (contentless FTS5): the triggers
//! already supply the mapped values explicitly, BM25 / MATCH behave
//! identically, and the column naming on `event_log` stays as specified.
//!
//! [`init`] applies the whole schema idempotently against any
//! [`rusqlite::Connection`] — it does not open files, read globals, or
//! choose a path. That's a deliberate DIP boundary: callers inject the
//! connection, so the schema is trivially testable in-memory and reusable
//! across stores that share a database file.

use rusqlite::Connection;

/// All DDL for the event log. Every statement is `IF NOT EXISTS` so calling
/// `init` repeatedly is safe.
pub(crate) const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS event_log (
    id TEXT PRIMARY KEY,
    kind TEXT NOT NULL,
    ts TEXT NOT NULL,
    session_id TEXT NOT NULL,
    envelope_json TEXT NOT NULL,
    summary TEXT NOT NULL,
    tags_json TEXT NOT NULL DEFAULT '[]'
);
CREATE INDEX IF NOT EXISTS event_log_kind_ts ON event_log(kind, ts DESC);
CREATE INDEX IF NOT EXISTS event_log_session ON event_log(session_id, ts DESC);

CREATE VIRTUAL TABLE IF NOT EXISTS event_log_fts USING fts5(
    summary, tags,
    content='', tokenize='unicode61'
);

CREATE TRIGGER IF NOT EXISTS event_log_fts_insert AFTER INSERT ON event_log BEGIN
    INSERT INTO event_log_fts(rowid, summary, tags) VALUES (new.rowid, new.summary, new.tags_json);
END;

CREATE TRIGGER IF NOT EXISTS event_log_fts_delete AFTER DELETE ON event_log BEGIN
    INSERT INTO event_log_fts(event_log_fts, rowid, summary, tags) VALUES ('delete', old.rowid, old.summary, old.tags_json);
END;
"#;

/// Apply the event log schema to `conn`. Idempotent.
///
/// Takes a borrowed connection so the caller controls ownership, transaction
/// boundaries, and journal mode — this is the DIP seam for the module.
pub fn init(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(SCHEMA)
}
