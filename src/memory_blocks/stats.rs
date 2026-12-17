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
        let block = self
            .get_block(label)?
            .ok_or_else(|| OpenkbError::NotFound(label.to_string()))?;

        let mut results: Vec<RelatedBlock> = Vec::new();

        // Forward edges
        for rel in &block.related_to {
            if let (Some(rel_label), Some(relation)) = (
                rel.get("label").and_then(|v| v.as_str()),
                rel.get("relation").and_then(|v| v.as_str()),
            ) {
                results.push(RelatedBlock {
                    label: rel_label.to_string(),
                    relation: relation.to_string(),
                    direction: "outgoing".to_string(),
                });
            }
        }

        // Reverse edges
        let mut stmt = self.conn.prepare(
            "SELECT label, related_to FROM memory_blocks \
             WHERE related_to IS NOT NULL AND label != ?1",
        )?;
        let rows: Vec<(String, String)> = stmt
            .query_map(params![label], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?
            .filter_map(|r| r.ok())
            .collect();

        for (other_label, related_json) in &rows {
            if let Ok(rels) = serde_json::from_str::<Vec<serde_json::Value>>(related_json) {
                for rel in &rels {
                    if rel.get("label").and_then(|v| v.as_str()) == Some(label) {
                        if let Some(relation) = rel.get("relation").and_then(|v| v.as_str()) {
                            results.push(RelatedBlock {
                                label: other_label.clone(),
                                relation: relation.to_string(),
                                direction: "incoming".to_string(),
                            });
                        }
                    }
                }
            }
        }

        Ok(results)
    }
}
