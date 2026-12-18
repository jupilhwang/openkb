//! Recall pack building for memory blocks.
//!
//! Contains methods for building structured recall packs
//! based on different triggers (session_start, before_task, etc.).

use rusqlite::params;

use crate::error::Result;
use crate::types::RECALL_PER_SECTION_LIMIT;

use super::helpers::{clone_base_filters, row_to_block};
use super::types::{ListFilters, RecallPack};
use super::MemoryBlockStore;

impl MemoryBlockStore {
    /// Build a structured recall pack for the given trigger.
    pub fn recall(&self, trigger: &str, project: Option<&str>) -> Result<RecallPack> {
        let mut result: RecallPack = RecallPack::new();
        let base_filters = ListFilters {
            scope: Some("all".to_string()),
            project: project.map(|p| p.to_string()),
            include_global: project.is_some(),
            limit: Some(RECALL_PER_SECTION_LIMIT),
            ..Default::default()
        };

        match trigger {
            "session_start" => {
                result.insert(
                    "snapshots".to_string(),
                    self.recent_snapshots(&base_filters)?,
                );
                result.insert(
                    "error_patterns".to_string(),
                    self.list_blocks(&ListFilters {
                        memory_type: Some("error-pattern".to_string()),
                        ..clone_base_filters(&base_filters)
                    })?,
                );
                result.insert(
                    "preferences".to_string(),
                    self.list_blocks(&ListFilters {
                        memory_type: Some("user-preference".to_string()),
                        ..clone_base_filters(&base_filters)
                    })?,
                );
                result.insert(
                    "reflexions".to_string(),
                    self.list_blocks(&ListFilters {
                        memory_type: Some("reflexion".to_string()),
                        ..clone_base_filters(&base_filters)
                    })?,
                );
                result.insert(
                    "analyses".to_string(),
                    self.list_blocks(&ListFilters {
                        memory_type: Some("analysis".to_string()),
                        ..clone_base_filters(&base_filters)
                    })?,
                );
                // Wiki pages: up to 5 most recently updated (not Index)
                {
                    let mut stmt = self.conn.prepare(
                        r#"SELECT * FROM memory_blocks
                           WHERE label LIKE 'Wiki/%'
                             AND label != 'Wiki/Index'
                           ORDER BY updated_at DESC
                           LIMIT ?1"#,
                    )?;
                    let mut wiki_pages: Vec<_> = stmt
                        .query_map(params![RECALL_PER_SECTION_LIMIT as i64], row_to_block)?
                        .filter_map(|r| r.ok())
                        .collect();

                    // Populate backlink count for each wiki page
                    for page in &mut wiki_pages {
                        // Escape LIKE wildcards and SQL special chars for safe parameterized query.
                        // Backslash must be escaped first to avoid interfering with other escapes.
                        let escaped = page
                            .label
                            .replace("\\", "\\\\")   // Escape backslash
                            .replace("%", "\\%")     // Escape LIKE wildcard %
                            .replace("_", "\\_")     // Escape LIKE wildcard _
                            .replace("'", "''");     // Escape single quote for SQL
                        let count: usize = self.conn.query_row(
                            "SELECT COUNT(*) FROM memory_blocks \
                             WHERE related_to IS NOT NULL \
                             AND related_to LIKE '%\"label\":\"' || ?1 || '\"%' ESCAPE '\\'",
                            params![escaped],
                            |row| row.get(0),
                        ).unwrap_or(0);
                        page.backlink_count = count;
                    }

                    result.insert("wiki_pages".to_string(), wiki_pages);
                }
            }
            "before_task" => {
                result.insert(
                    "error_patterns".to_string(),
                    self.list_blocks(&ListFilters {
                        memory_type: Some("error-pattern".to_string()),
                        ..clone_base_filters(&base_filters)
                    })?,
                );
                result.insert(
                    "analyses".to_string(),
                    self.list_blocks(&ListFilters {
                        memory_type: Some("analysis".to_string()),
                        ..clone_base_filters(&base_filters)
                    })?,
                );
                result.insert(
                    "preferences".to_string(),
                    self.list_blocks(&ListFilters {
                        memory_type: Some("user-preference".to_string()),
                        ..clone_base_filters(&base_filters)
                    })?,
                );
            }
            "before_delegate" => {
                result.insert(
                    "snapshots".to_string(),
                    self.recent_snapshots(&base_filters)?,
                );
                result.insert(
                    "error_patterns".to_string(),
                    self.list_blocks(&ListFilters {
                        memory_type: Some("error-pattern".to_string()),
                        ..clone_base_filters(&base_filters)
                    })?,
                );
                result.insert(
                    "preferences".to_string(),
                    self.list_blocks(&ListFilters {
                        memory_type: Some("user-preference".to_string()),
                        ..clone_base_filters(&base_filters)
                    })?,
                );
                result.insert(
                    "handoffs".to_string(),
                    self.list_blocks(&ListFilters {
                        memory_type: Some("handoff".to_string()),
                        ..clone_base_filters(&base_filters)
                    })?,
                );
                result.insert(
                    "analyses".to_string(),
                    self.list_blocks(&ListFilters {
                        memory_type: Some("analysis".to_string()),
                        ..clone_base_filters(&base_filters)
                    })?,
                );
            }
            "on_failure" => {
                result.insert(
                    "error_patterns".to_string(),
                    self.list_blocks(&ListFilters {
                        memory_type: Some("error-pattern".to_string()),
                        ..clone_base_filters(&base_filters)
                    })?,
                );
                result.insert(
                    "reflexions".to_string(),
                    self.list_blocks(&ListFilters {
                        memory_type: Some("reflexion".to_string()),
                        ..clone_base_filters(&base_filters)
                    })?,
                );
                result.insert(
                    "snapshots".to_string(),
                    self.recent_snapshots(&base_filters)?,
                );
                result.insert(
                    "analyses".to_string(),
                    self.list_blocks(&ListFilters {
                        memory_type: Some("analysis".to_string()),
                        ..clone_base_filters(&base_filters)
                    })?,
                );
            }
            _ => {}
        }

        Ok(result)
    }

    /// Session snapshots, newest first. `list_blocks` orders by label, which
    /// says nothing about recency for snapshot labels.
    // ponytail: loads every live snapshot before truncating; consolidate keeps the count small.
    fn recent_snapshots(&self, base: &ListFilters) -> Result<Vec<super::types::MemoryBlock>> {
        let mut blocks = self.list_blocks(&ListFilters {
            memory_type: Some("session-snapshot".to_string()),
            limit: None,
            ..clone_base_filters(base)
        })?;
        blocks.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
        blocks.truncate(base.limit.unwrap_or(RECALL_PER_SECTION_LIMIT));
        Ok(blocks)
    }
}
