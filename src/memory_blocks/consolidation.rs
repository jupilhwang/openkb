//! Consolidation operations for memory blocks.
//!
//! Contains methods for:
//! - Full consolidation (decay archival → dedup → capacity → purge)
//! - Similarity-based deduplication
//! - Content merging
//! - Expired block purging

use std::collections::{HashMap, HashSet};

use chrono::Utc;
use rusqlite::params;

use crate::error::{RememError, Result};

use super::helpers::{extract_label_prefix, row_to_block, similarity_ratio};
use super::types::{ConsolidationResult, ListFilters, MemoryBlock};
use super::MemoryBlockStore;

impl MemoryBlockStore {
    /// Run full consolidation: decay archival → dedup → capacity → purge.
    pub fn consolidate(
        &self,
        decay_threshold: f64,
        similarity_threshold: f64,
        merge_content: bool,
    ) -> Result<ConsolidationResult> {
        // Phase 1: Archive blocks with low retention score
        let active = self.list_blocks(&ListFilters {
            include_archived: false,
            include_event_logs: true,
            ..Default::default()
        })?;
        let total_evaluated = active.len();

        let mut archived_count = 0;
        for block in &active {
            if self.is_protected(block) {
                continue;
            }
            let retention = self.retention_score(block);
            if retention < decay_threshold {
                self.archive_block(&block.label)?;
                archived_count += 1;
            }
        }

        // Phase 2: Similarity-based dedup
        let (dedup_archived, merge_count) =
            self.dedup_by_similarity(similarity_threshold, merge_content)?;

        // Phase 3: Enforce capacity
        let capacity_archived = self.enforce_capacity()?;
        archived_count += capacity_archived;

        // Phase 4: Purge expired archived blocks
        let purged_count = self.purge_expired()?;

        Ok(ConsolidationResult {
            archived_count: archived_count + dedup_archived,
            total_evaluated,
            decay_threshold,
            dedup_archived_count: dedup_archived,
            merge_count,
            purged_count,
        })
    }

    /// Dedup active blocks by similarity within label-prefix groups.
    pub(crate) fn dedup_by_similarity(
        &self,
        similarity_threshold: f64,
        merge_content: bool,
    ) -> Result<(usize, usize)> {
        let active = self.list_blocks(&ListFilters {
            include_archived: false,
            include_event_logs: true,
            ..Default::default()
        })?;

        // Group by label prefix
        let mut groups: HashMap<String, Vec<(f64, MemoryBlock)>> = HashMap::new();
        for block in active {
            if let Some(prefix) = extract_label_prefix(&block.label) {
                let score = self.retention_score(&block);
                groups.entry(prefix).or_default().push((score, block));
            }
        }

        let mut total_archived = 0;
        let mut total_merged = 0;

        for (_prefix, mut members) in groups {
            if members.len() < 2 {
                continue;
            }
            // Sort by retention descending (highest first = survivor priority)
            members.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));

            let mut archived_labels: HashSet<String> = HashSet::new();

            for i in 0..members.len() {
                if archived_labels.contains(&members[i].1.label) {
                    continue;
                }
                if self.is_protected(&members[i].1) {
                    continue;
                }
                for j in (i + 1)..members.len() {
                    if archived_labels.contains(&members[j].1.label) {
                        continue;
                    }
                    if self.is_protected(&members[j].1) {
                        continue;
                    }
                    let ratio = similarity_ratio(&members[i].1.content, &members[j].1.content);
                    if ratio >= similarity_threshold {
                        if merge_content {
                            self.merge_into_survivor(&members[i].1.label, &members[j].1)?;
                            total_merged += 1;
                        }
                        self.archive_block(&members[j].1.label)?;
                        archived_labels.insert(members[j].1.label.clone());
                        total_archived += 1;
                    }
                }
            }
        }

        Ok((total_archived, total_merged))
    }

    /// Merge unique content from duplicate into survivor.
    pub(crate) fn merge_into_survivor(
        &self,
        survivor_label: &str,
        duplicate: &MemoryBlock,
    ) -> Result<()> {
        let survivor = self
            .get_block(survivor_label)?
            .ok_or_else(|| RememError::NotFound(survivor_label.to_string()))?;

        let survivor_lines: Vec<&str> = survivor.content.split('\n').collect();
        let survivor_set: HashSet<&str> = survivor_lines.iter().copied().collect();
        let new_lines: Vec<&str> = duplicate
            .content
            .split('\n')
            .filter(|ln| !survivor_set.contains(ln))
            .collect();

        let merged_content = if new_lines.is_empty() {
            survivor.content.clone()
        } else {
            let mut all_lines: Vec<&str> = survivor_lines;
            all_lines.extend(new_lines);
            all_lines.join("\n")
        };

        let mut related = survivor.related_to.clone();
        related.push(serde_json::json!({
            "label": duplicate.label,
            "relation": "merged_from"
        }));

        let mut updated = survivor;
        updated.content = merged_content;
        updated.related_to = related;
        self.set_block(&updated)
    }

    /// Purge archived blocks past grace period.
    pub(crate) fn purge_expired(&self) -> Result<usize> {
        let cutoff = Utc::now() - chrono::Duration::days(self.purge_grace_days as i64);
        let cutoff_iso = cutoff.to_rfc3339();

        let mut stmt = self.conn.prepare(
            "SELECT * FROM memory_blocks \
             WHERE archived = 1 AND archived_at IS NOT NULL AND archived_at < ?1",
        )?;
        let rows = stmt.query_map(params![cutoff_iso], row_to_block)?;
        let blocks: Vec<MemoryBlock> = rows.filter_map(|r| r.ok()).collect();

        let mut purged = 0;
        for block in &blocks {
            if self.is_protected(block) {
                continue;
            }
            self.conn.execute(
                "DELETE FROM memory_blocks WHERE label = ?1",
                params![block.label],
            )?;
            purged += 1;
        }

        Ok(purged)
    }
}
