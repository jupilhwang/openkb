//! CRUD operations for memory blocks.
//!
//! Contains the core database operations:
//! - `get_block` - Retrieve a block by label
//! - `set_block` - Create or update a block
//! - `delete_block` - Remove a block
//! - `list_blocks` - List blocks with filters
//! - `update_block` - Update block metadata
//! - `replace_content` - Replace content in a block

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use rusqlite::params;

use crate::error::{OpenkbError, Result};
use crate::types::DEFAULT_IMPORTANCE;

use super::helpers::{
    extract_wiki_links, infer_memory_type, is_verification_due, normalize_optional_text,
    normalize_verify_by, row_to_block, truncate_to_limit, validate_label,
};
use super::types::{BlockUpdates, ListFilters, MemoryBlock};
use super::MemoryBlockStore;

impl MemoryBlockStore {
    /// Get a block by label, or None if not found.
    pub fn get_block(&self, label: &str) -> Result<Option<MemoryBlock>> {
        validate_label(label)?;
        if label == "Wiki/Index" {
            self.flush_wiki_index()?;
        }
        let mut stmt = self
            .conn
            .prepare("SELECT * FROM memory_blocks WHERE label = ?1")?;
        let mut rows = stmt.query_map(params![label], row_to_block)?;
        match rows.next() {
            Some(Ok(block)) => Ok(Some(block)),
            Some(Err(e)) => Err(OpenkbError::Database(e)),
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
                return Err(OpenkbError::ReadOnly(block.label.clone()));
            }
        }

        // Resolve memory type: infer if not explicitly set or "general"
        let memory_type = if block.memory_type == "general" || block.memory_type.is_empty() {
            infer_memory_type(&block.label, &block.tags)
        } else {
            block.memory_type.clone()
        };

        if memory_type == super::trace::TRACE_TYPE {
            super::trace::ReasoningTrace::parse(&block.content)?;
        }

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
            .or_else(|| block.created_at.clone())
            .unwrap_or_else(|| now.clone());

        // Preserve updated_at from input for new blocks (allows setting historical dates);
        // for existing blocks, always update to now.
        let updated_at = if existing.is_some() {
            now.clone()
        } else {
            block.updated_at.clone().unwrap_or_else(|| now.clone())
        };

        let frequency = if let Some(ref ex) = existing {
            ex.frequency
        } else {
            block.frequency
        };
        let last_accessed = existing.as_ref().and_then(|e| e.last_accessed.clone());
        let archived = existing.as_ref().map(|e| e.archived).unwrap_or(false);

        let content = truncate_to_limit(&block.content, block.limit);
        let prediction = normalize_optional_text(block.prediction.as_deref());
        let verify_by = normalize_verify_by(block.verify_by.as_deref())?;
        let outcome = normalize_optional_text(block.outcome.as_deref());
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
              last_accessed, archived, related_to, memory_type, durability, \
              prediction, verify_by, outcome) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20)",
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
                updated_at,
                importance,
                frequency,
                last_accessed,
                archived as i32,
                related_json,
                memory_type,
                durability,
                prediction,
                verify_by,
                outcome,
            ],
        )?;

        // Auto-populate related_to from [[WikiLink]] references for wiki pages
        if block.label.starts_with("Wiki/")
            && block.label != "Wiki/Index"
            && !block.label.starts_with("Wiki/Category/")
        {
            self.update_wiki_links(&block.label, &content, existing.as_ref(), &block.related_to)?;
        }

        // Auto-maintain Wiki/Index when a wiki page is written
        if block.label.starts_with("Wiki/") && block.label != "Wiki/Index" {
            self.update_wiki_index()?;
        }

        Ok(())
    }

    /// Delete a block by label. Returns error if read-only or not found.
    pub fn delete_block(&self, label: &str) -> Result<()> {
        validate_label(label)?;
        let block = self
            .get_block(label)?
            .ok_or_else(|| OpenkbError::NotFound(label.to_string()))?;
        if block.read_only {
            return Err(OpenkbError::ReadOnly(label.to_string()));
        }
        self.conn
            .execute("DELETE FROM memory_blocks WHERE label = ?1", params![label])?;
        self.forget_label(label)?;
        Ok(())
    }

    /// List blocks with optional filters.
    pub fn list_blocks(&self, filters: &ListFilters) -> Result<Vec<MemoryBlock>> {
        self.flush_wiki_index()?;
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
            .ok_or_else(|| OpenkbError::NotFound(label.to_string()))?;
        if block.read_only {
            return Err(OpenkbError::ReadOnly(label.to_string()));
        }

        let new_scope = updates.scope.as_deref().unwrap_or(&block.scope);
        let new_project = match &updates.project {
            Some(p) => p.as_deref(),
            None => block.project.as_deref(),
        };
        let new_desc = updates.description.as_deref().unwrap_or(&block.description);
        let new_limit = updates.limit.unwrap_or(block.limit);
        let new_tags = updates.tags.as_ref().unwrap_or(&block.tags);
        let new_importance = updates
            .importance
            .unwrap_or(block.importance)
            .clamp(0.0, 1.0);
        let tags_json = serde_json::to_string(new_tags).unwrap_or_else(|_| "[]".to_string());
        let content = truncate_to_limit(&block.content, new_limit);
        let new_prediction = match updates.prediction.as_deref() {
            Some(v) => normalize_optional_text(Some(v)),
            None => block.prediction.clone(),
        };
        let new_verify_by = match updates.verify_by.as_deref() {
            Some(v) => normalize_verify_by(Some(v))?,
            None => block.verify_by.clone(),
        };
        let new_outcome = match updates.outcome.as_deref() {
            Some(v) => normalize_optional_text(Some(v)),
            None => block.outcome.clone(),
        };
        let now = Utc::now().to_rfc3339();

        self.conn.execute(
            "UPDATE memory_blocks \
             SET scope=?1, project=?2, description=?3, \"limit\"=?4, tags=?5, \
                 content=?6, prediction=?7, verify_by=?8, outcome=?9, updated_at=?10, \
                 importance=?12 \
             WHERE label=?11",
            params![
                new_scope,
                new_project,
                new_desc,
                new_limit,
                tags_json,
                content,
                new_prediction,
                new_verify_by,
                new_outcome,
                now,
                label,
                new_importance,
            ],
        )?;

        Ok(())
    }

    /// List active blocks whose verification deadline has passed and have no outcome yet.
    pub fn list_due_verifications(&self, now: DateTime<Utc>) -> Result<Vec<MemoryBlock>> {
        let mut blocks = self.list_blocks(&ListFilters {
            include_event_logs: true,
            ..Default::default()
        })?;
        blocks.retain(|b| is_verification_due(b.verify_by.as_deref(), b.outcome.as_deref(), now));
        blocks.sort_by(|a, b| {
            a.verify_by
                .cmp(&b.verify_by)
                .then_with(|| a.label.cmp(&b.label))
        });
        Ok(blocks)
    }

    /// Replace first occurrence of `old_str` with `new_str` in a block's content.
    pub fn replace_content(&self, label: &str, old_str: &str, new_str: &str) -> Result<()> {
        let block = self
            .get_block(label)?
            .ok_or_else(|| OpenkbError::NotFound(label.to_string()))?;

        if !block.content.contains(old_str) {
            return Err(OpenkbError::MemoryBlock(format!(
                "String '{old_str}' not found in block '{label}'"
            )));
        }

        let new_content = block.content.replacen(old_str, new_str, 1);
        let mut updated = block;
        updated.content = new_content;
        self.set_block(&updated)
    }

    /// Diff auto-generated WikiLinks while preserving caller-supplied relations.
    fn update_wiki_links(
        &self,
        label: &str,
        content: &str,
        previous: Option<&MemoryBlock>,
        supplied_related: &[serde_json::Value],
    ) -> Result<()> {
        let links: Vec<_> = extract_wiki_links(content)
            .into_iter()
            .filter(|(target, _)| target != label)
            .collect();
        let previous_auto: std::collections::HashSet<String> = previous
            .map(|b| {
                b.related_to
                    .iter()
                    .filter(|r| r.get("relation").and_then(|v| v.as_str()) == Some("references"))
                    .filter_map(|r| r.get("label").and_then(|v| v.as_str()).map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        let new_targets: std::collections::HashSet<&str> =
            links.iter().map(|(target, _)| target.as_str()).collect();
        let now = Utc::now().to_rfc3339();

        let mut related_to: Vec<serde_json::Value> = supplied_related
            .iter()
            .filter(|r| {
                let old_auto = r.get("relation").and_then(|v| v.as_str()) == Some("references")
                    && r.get("label")
                        .and_then(|v| v.as_str())
                        .is_some_and(|target| previous_auto.contains(target));
                !old_auto
            })
            .cloned()
            .collect();
        for (target, relation) in &links {
            let link = serde_json::json!({"label": target, "relation": relation});
            if !related_to.contains(&link) {
                related_to.push(link);
            }
        }
        let related_json = serde_json::to_string(&related_to)?;
        self.conn.execute(
            "UPDATE memory_blocks SET related_to = ?1, updated_at = ?2 WHERE label = ?3",
            params![related_json, now, label],
        )?;

        // Remove backlinks that the old content no longer supports.
        for old_target in previous_auto
            .iter()
            .filter(|target| !new_targets.contains(target.as_str()))
        {
            if let Some(target_block) = self.get_block(old_target)? {
                if target_block.read_only {
                    continue;
                }
                let updated_related: Vec<_> = target_block
                    .related_to
                    .iter()
                    .filter(|r| {
                        !(r.get("label").and_then(|v| v.as_str()) == Some(label)
                            && r.get("relation").and_then(|v| v.as_str()) == Some("referenced_by"))
                    })
                    .cloned()
                    .collect();
                if updated_related.len() != target_block.related_to.len() {
                    self.conn.execute(
                        "UPDATE memory_blocks SET related_to = ?1, updated_at = ?2 WHERE label = ?3",
                        params![serde_json::to_string(&updated_related)?, now, old_target],
                    )?;
                }
            }
        }

        for (target, _) in &links {
            if let Some(target_block) = self.get_block(target)? {
                if target_block.read_only {
                    continue;
                }
                let has_backlink = target_block.related_to.iter().any(|r| {
                    r.get("label").and_then(|v| v.as_str()) == Some(label)
                        && r.get("relation").and_then(|v| v.as_str()) == Some("referenced_by")
                });
                if !has_backlink {
                    let mut updated_related = target_block.related_to.clone();
                    updated_related.push(serde_json::json!({
                        "label": label,
                        "relation": "referenced_by"
                    }));
                    self.conn.execute(
                        "UPDATE memory_blocks SET related_to = ?1, updated_at = ?2 WHERE label = ?3",
                        params![serde_json::to_string(&updated_related)?, now, target],
                    )?;
                }
            }
        }
        Ok(())
    }

    // ---------------------------------------------------------------------------
    // Wiki namespace
    // ---------------------------------------------------------------------------

    /// Rebuild the `Wiki/Index` table-of-contents from scratch.
    ///
    /// Queries all blocks whose label starts with `Wiki/` (excluding `Wiki/Index`
    /// itself and `Wiki/Category/*`), groups them by the first path segment after
    /// `Wiki/`, and writes a Markdown-formatted index.
    pub fn update_wiki_index(&self) -> Result<()> {
        self.wiki_index_dirty.set(true);
        let now = Utc::now().timestamp_millis() as u64;
        let last = self.last_index_update_at.get();
        if last > 0 && now.saturating_sub(last) < 5000 {
            return Ok(());
        }
        self.rebuild_wiki_index()
    }

    fn flush_wiki_index(&self) -> Result<()> {
        if self.wiki_index_dirty.get() {
            self.rebuild_wiki_index()?;
        }
        Ok(())
    }

    fn rebuild_wiki_index(&self) -> Result<()> {
        self.wiki_index_dirty.set(false);
        self.last_index_update_at
            .set(Utc::now().timestamp_millis() as u64);
        let mut stmt = self.conn.prepare(
            r#"SELECT * FROM memory_blocks
               WHERE label LIKE 'Wiki/%'
                 AND label != 'Wiki/Index'
                 AND label NOT LIKE 'Wiki/Category/%'
                 AND archived = 0
               ORDER BY label"#,
        )?;
        let blocks: Vec<MemoryBlock> = stmt
            .query_map([], row_to_block)?
            .filter_map(|r| r.ok())
            .collect();

        // Group by first path segment after "Wiki/"
        let mut groups: BTreeMap<String, Vec<&MemoryBlock>> = BTreeMap::new();
        for block in &blocks {
            let rest = block.label.strip_prefix("Wiki/").unwrap_or("");
            if let Some(category) = rest.split('/').next() {
                if !category.is_empty() {
                    groups.entry(category.to_string()).or_default().push(block);
                }
            }
        }

        // Build Markdown-formatted index
        let now = Utc::now().to_rfc3339();
        let mut content = format!("# Wiki Index\n*Last updated: {now}*\n\n");
        for (category, members) in &groups {
            content.push_str(&format!("## {} ({})\n", category, members.len()));
            for block in members {
                let snippet = block
                    .content
                    .lines()
                    .next()
                    .map(|s| {
                        let trimmed = s.trim();
                        if trimmed.len() > 80 {
                            let end = trimmed.floor_char_boundary(80);
                            format!("{}...", &trimmed[..end])
                        } else {
                            trimmed.to_string()
                        }
                    })
                    .unwrap_or_default();
                content.push_str(&format!("- [[{}]] — {}\n", block.label, snippet));
            }
            content.push('\n');
        }

        let index_block = MemoryBlock {
            label: "Wiki/Index".to_string(),
            content,
            tags: vec!["wiki".to_string(), "index".to_string()],
            importance: 0.9,
            durability: "durable".to_string(),
            ..Default::default()
        };
        self.set_block(&index_block)?;
        Ok(())
    }
}
