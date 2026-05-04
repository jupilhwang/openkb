//! CRUD operations for memory blocks.
//!
//! Contains the core database operations:
//! - `get_block` - Retrieve a block by label
//! - `set_block` - Create or update a block
//! - `delete_block` - Remove a block
//! - `list_blocks` - List blocks with filters
//! - `update_block` - Update block metadata
//! - `replace_content` - Replace content in a block

use chrono::Utc;
use rusqlite::params;

use crate::error::{RememError, Result};
use crate::types::DEFAULT_IMPORTANCE;

use super::helpers::{infer_memory_type, row_to_block, truncate_to_limit, validate_label};
use super::types::{BlockUpdates, ListFilters, MemoryBlock};
use super::MemoryBlockStore;

impl MemoryBlockStore {
    /// Get a block by label, or None if not found.
    pub fn get_block(&self, label: &str) -> Result<Option<MemoryBlock>> {
        validate_label(label)?;
        let mut stmt = self
            .conn
            .prepare("SELECT * FROM memory_blocks WHERE label = ?1")?;
        let mut rows = stmt.query_map(params![label], row_to_block)?;
        match rows.next() {
            Some(Ok(block)) => Ok(Some(block)),
            Some(Err(e)) => Err(RememError::Database(e)),
            None => Ok(None),
        }
    }

    /// Set (upsert) a memory block.
    ///
    /// If the block already exists and is read-only, returns an error.
    /// Content is truncated to the block's limit.
    pub fn set_block(&self, block: &MemoryBlock) -> Result<()> {
        validate_label(&block.label)?;

        let existing = self.get_block(&block.label)?;
        if let Some(ref ex) = existing {
            if ex.read_only {
                return Err(RememError::ReadOnly(block.label.clone()));
            }
        }

        // Resolve memory type: infer if not explicitly set or "general"
        let memory_type = if block.memory_type == "general" || block.memory_type.is_empty() {
            infer_memory_type(&block.label, &block.tags)
        } else {
            block.memory_type.clone()
        };

        // Resolve durability
        let durability = if block.durability.is_empty() {
            if memory_type == "analysis" {
                "candidate".to_string()
            } else {
                "transient".to_string()
            }
        } else {
            block.durability.clone()
        };

        // Resolve importance
        let importance = if memory_type == "analysis"
            && (block.importance - DEFAULT_IMPORTANCE).abs() < f64::EPSILON
            && existing.is_none()
        {
            0.7
        } else {
            block.importance.clamp(0.0, 1.0)
        };

        let now = Utc::now().to_rfc3339();
        let created_at = existing
            .as_ref()
            .and_then(|e| e.created_at.clone())
            .unwrap_or_else(|| now.clone());

        let frequency = existing.as_ref().map(|e| e.frequency).unwrap_or(0);
        let last_accessed = existing.as_ref().and_then(|e| e.last_accessed.clone());
        let archived = existing.as_ref().map(|e| e.archived).unwrap_or(false);

        let content = truncate_to_limit(&block.content, block.limit);
        let tags_json = serde_json::to_string(&block.tags).unwrap_or_else(|_| "[]".to_string());
        let related_json = if block.related_to.is_empty() {
            None
        } else {
            Some(serde_json::to_string(&block.related_to).unwrap_or_else(|_| "[]".to_string()))
        };

        self.conn.execute(
            "INSERT OR REPLACE INTO memory_blocks \
             (label, content, description, scope, project, tags, \"limit\", \
              read_only, created_at, updated_at, importance, frequency, \
              last_accessed, archived, related_to, memory_type, durability) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)",
            params![
                block.label,
                content,
                block.description,
                block.scope,
                block.project,
                tags_json,
                block.limit,
                block.read_only as i32,
                created_at,
                now,
                importance,
                frequency,
                last_accessed,
                archived as i32,
                related_json,
                memory_type,
                durability,
            ],
        )?;

        Ok(())
    }

    /// Delete a block by label. Returns error if read-only or not found.
    pub fn delete_block(&self, label: &str) -> Result<()> {
        validate_label(label)?;
        let block = self
            .get_block(label)?
            .ok_or_else(|| RememError::NotFound(label.to_string()))?;
        if block.read_only {
            return Err(RememError::ReadOnly(label.to_string()));
        }
        self.conn
            .execute("DELETE FROM memory_blocks WHERE label = ?1", params![label])?;
        Ok(())
    }

    /// List blocks with optional filters.
    pub fn list_blocks(&self, filters: &ListFilters) -> Result<Vec<MemoryBlock>> {
        let mut conditions: Vec<String> = Vec::new();
        let mut param_values: Vec<Box<dyn rusqlite::types::ToSql>> = Vec::new();

        if let Some(ref scope) = filters.scope {
            if scope != "all" {
                conditions.push("scope = ?".to_string());
                param_values.push(Box::new(scope.clone()));
            }
        }

        if let Some(ref project) = filters.project {
            if filters.include_global {
                conditions.push("(project = ? OR project IS NULL)".to_string());
            } else {
                conditions.push("project = ?".to_string());
            }
            param_values.push(Box::new(project.clone()));
        }

        if !filters.include_archived {
            conditions.push("archived = 0".to_string());
        }

        if let Some(ref mt) = filters.memory_type {
            conditions.push("memory_type = ?".to_string());
            param_values.push(Box::new(mt.clone()));
        } else if !filters.include_event_logs {
            conditions.push("(memory_type IS NULL OR memory_type != 'event-log')".to_string());
        }

        if let Some(ref exclude) = filters.exclude_types {
            if !exclude.is_empty() {
                let placeholders: Vec<String> = exclude.iter().map(|_| "?".to_string()).collect();
                conditions.push(format!(
                    "(memory_type IS NULL OR memory_type NOT IN ({}))",
                    placeholders.join(",")
                ));
                for t in exclude {
                    param_values.push(Box::new(t.clone()));
                }
            }
        }

        let mut query = "SELECT * FROM memory_blocks".to_string();
        if !conditions.is_empty() {
            query.push_str(" WHERE ");
            query.push_str(&conditions.join(" AND "));
        }
        query.push_str(" ORDER BY label");

        // Apply SQL LIMIT when no post-fetch tag filtering needed
        if let Some(limit) = filters.limit {
            if filters.tags.is_none() {
                query.push_str(" LIMIT ?");
                param_values.push(Box::new(limit as i64));
            }
        }

        let params_refs: Vec<&dyn rusqlite::types::ToSql> =
            param_values.iter().map(|p| p.as_ref()).collect();

        let mut stmt = self.conn.prepare(&query)?;
        let rows = stmt.query_map(params_refs.as_slice(), row_to_block)?;
        let mut blocks: Vec<MemoryBlock> = rows.filter_map(|r| r.ok()).collect();

        // Post-fetch tag filtering
        if let Some(ref tags) = filters.tags {
            blocks.retain(|b| tags.iter().all(|t| b.tags.contains(t)));
            if let Some(limit) = filters.limit {
                blocks.truncate(limit);
            }
        }

        Ok(blocks)
    }

    /// Update block metadata (scope, project, description, limit, tags).
    pub fn update_block(&self, label: &str, updates: &BlockUpdates) -> Result<()> {
        validate_label(label)?;
        let block = self
            .get_block(label)?
            .ok_or_else(|| RememError::NotFound(label.to_string()))?;
        if block.read_only {
            return Err(RememError::ReadOnly(label.to_string()));
        }

        let new_scope = updates.scope.as_deref().unwrap_or(&block.scope);
        let new_project = match &updates.project {
            Some(p) => p.as_deref(),
            None => block.project.as_deref(),
        };
        let new_desc = updates.description.as_deref().unwrap_or(&block.description);
        let new_limit = updates.limit.unwrap_or(block.limit);
        let new_tags = updates.tags.as_ref().unwrap_or(&block.tags);
        let tags_json = serde_json::to_string(new_tags).unwrap_or_else(|_| "[]".to_string());
        let content = truncate_to_limit(&block.content, new_limit);
        let now = Utc::now().to_rfc3339();

        self.conn.execute(
            "UPDATE memory_blocks \
             SET scope=?1, project=?2, description=?3, \"limit\"=?4, tags=?5, \
                 content=?6, updated_at=?7 \
             WHERE label=?8",
            params![
                new_scope,
                new_project,
                new_desc,
                new_limit,
                tags_json,
                content,
                now,
                label
            ],
        )?;

        Ok(())
    }

    /// Replace first occurrence of `old_str` with `new_str` in a block's content.
    pub fn replace_content(&self, label: &str, old_str: &str, new_str: &str) -> Result<()> {
        let block = self
            .get_block(label)?
            .ok_or_else(|| RememError::NotFound(label.to_string()))?;

        if !block.content.contains(old_str) {
            return Err(RememError::MemoryBlock(format!(
                "String '{old_str}' not found in block '{label}'"
            )));
        }

        let new_content = block.content.replacen(old_str, new_str, 1);
        let mut updated = block;
        updated.content = new_content;
        self.set_block(&updated)
    }
}
