//! Statistics and related block operations.
//!
//! Contains methods for:
//! - Memory health statistics
//! - Related block discovery

use rusqlite::params;

use crate::error::{OpenkbError, Result};

use super::helpers::validate_label;
use super::types::{MemoryStats, RelatedBlock};
use super::MemoryBlockStore;

impl MemoryBlockStore {
    /// Return memory health statistics.
    pub fn get_stats(&self) -> Result<MemoryStats> {
        let total: usize =
            self.conn
                .query_row("SELECT COUNT(*) FROM memory_blocks", [], |row| row.get(0))?;

        let active: usize = self.conn.query_row(
            "SELECT COUNT(*) FROM memory_blocks WHERE archived = 0",
            [],
            |row| row.get(0),
        )?;

        let archived = total - active;

        let avg_importance: f64 = self.conn.query_row(
            "SELECT COALESCE(AVG(importance), 0.0) FROM memory_blocks",
            [],
            |row| row.get(0),
        )?;

        let avg_age_days: f64 = self
            .conn
            .query_row(
                "SELECT COALESCE(AVG(julianday('now') - julianday(created_at)), 0.0) FROM memory_blocks",
                [],
                |row| row.get(0),
            )?;

        let mut stmt = self.conn.prepare(
            "SELECT label, frequency FROM memory_blocks ORDER BY frequency DESC LIMIT 5",
        )?;
        let top_patterns: Vec<(String, u32)> = stmt
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, u32>(1)?))
            })?
            .filter_map(|r| r.ok())
            .collect();

        let capacity_bytes_used: usize = self.conn.query_row(
            "SELECT COALESCE(SUM(LENGTH(content)), 0) FROM memory_blocks WHERE archived = 0",
            [],
            |row| row.get(0),
        )?;

        Ok(MemoryStats {
            total,
            active,
            archived,
            avg_importance,
            avg_age_days,
            top_patterns,
            capacity_entries_max: self.max_entries,
            capacity_entries_used: active,
            capacity_bytes_max: self.max_bytes,
            capacity_bytes_used,
        })
    }

    /// Get 1-hop related blocks: forward refs + reverse refs.
    pub fn get_related(&self, label: &str) -> Result<Vec<RelatedBlock>> {
        validate_label(label)?;
        if self.get_block(label)?.is_none() && !self.doc_node_exists(label)? {
            return Err(OpenkbError::NotFound(label.to_string()));
        }
        // Both directions come from memory_links, which covers related_to JSON
        // and system edges (supersede, mentions, possible_duplicate).
        let mut stmt = self.conn.prepare(
            "SELECT dst, relation, 'outgoing' FROM memory_links WHERE src = ?1 AND dst != ?1 \
             UNION \
             SELECT src, relation, 'incoming' FROM memory_links WHERE dst = ?1 AND src != ?1",
        )?;
        let rows = stmt.query_map(params![label], |r| {
            Ok(RelatedBlock {
                label: r.get(0)?,
                relation: r.get(1)?,
                direction: r.get(2)?,
            })
        })?;
        Ok(rows.filter_map(|r| r.ok()).collect())
    }
}
