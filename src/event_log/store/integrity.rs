//! Integrity & test-only helpers for [`EventStore`].
//!
//! Public:
//! * [`EventStore::check_fts_integrity`] — runs the FTS5 built-in integrity
//!   check.
//!
//! Test-only (`#[cfg(test)]`):
//! * [`EventStore::corrupt_fts_for_test`] — drops the FTS5 table to simulate
//!   corruption.
//! * [`EventStore::delete_for_test`] — raw row delete to exercise the FTS5
//!   DELETE trigger.
//! * [`EventStore::fts_row_count`] — count rows in the FTS5 mirror.

use super::EventStore;
use crate::event_log::types::Result;

impl EventStore {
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
    pub(in crate::event_log) fn delete_for_test(&self, id: ulid::Ulid) -> Result<usize> {
        let n = self.conn.execute(
            "DELETE FROM event_log WHERE id = ?1",
            rusqlite::params![id.to_string()],
        )?;
        Ok(n)
    }

    /// Raw FTS5 row-count helper used only by tests to prove trigger behavior.
    #[cfg(test)]
    pub(in crate::event_log) fn fts_row_count(&self) -> Result<u64> {
        let n: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM event_log_fts", [], |row| row.get(0))?;
        Ok(n as u64)
    }
}
