//! Consolidation operations for memory blocks.
//!
//! Contains methods for:
//! - Full consolidation (decay archival → dedup → capacity → purge → alias review flags)
//! - Similarity-based deduplication
//! - Content merging
//! - Expired block purging

use std::collections::{HashMap, HashSet};

use chrono::Utc;
use rusqlite::params;

use crate::error::{OpenkbError, Result};
use crate::types::{
    AUTO_PROMOTE_MIN_AGE_DAYS, AUTO_PROMOTE_MIN_FREQUENCY, AUTO_PROMOTE_MIN_IMPORTANCE,
};

use super::helpers::{extract_label_prefix, row_to_block, similarity_ratio_thresholded};
use super::types::{ConsolidationResult, ListFilters, MemoryBlock};
use super::MemoryBlockStore;

impl MemoryBlockStore {
    /// Run full consolidation: decay archival → dedup → capacity → purge.
    fn consolidate_phases(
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

        // Phase 5: link recent blocks that name other blocks
        let links_added = self.link_mentions()?;
        // Phase 6: flag alias-named duplicates for review (never auto-archives)
        let review_flagged = self.flag_alias_duplicates()?;

        Ok(ConsolidationResult {
            review_flagged,
            links_added,
            archived_count: archived_count + dedup_archived,
            total_evaluated,
            decay_threshold,
            dedup_archived_count: dedup_archived,
            merge_count,
            purged_count,
        })
    }

    /// Full consolidation in one transaction: a failure part-way leaves nothing
    /// half-archived.
    pub fn consolidate(
        &self,
        decay_threshold: f64,
        similarity_threshold: f64,
        merge_content: bool,
    ) -> Result<ConsolidationResult> {
        self.conn.execute_batch("BEGIN IMMEDIATE")?;
        match self.consolidate_phases(decay_threshold, similarity_threshold, merge_content) {
            Ok(r) => match self.conn.execute_batch("COMMIT") {
                Ok(()) => Ok(r),
                Err(e) => {
                    let _ = self.conn.execute_batch("ROLLBACK");
                    Err(e.into())
                }
            },
            Err(e) => {
                let _ = self.conn.execute_batch("ROLLBACK");
                Err(e)
            }
        }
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

        // Match write-time dedup boundaries: never merge across projects or types.
        let mut groups: HashMap<(String, Option<String>, String), Vec<(f64, MemoryBlock)>> =
            HashMap::new();
        for block in active {
            // Traces are outcomes: merging a failure into a success would drop
            // one of them and leave non-JSON content that fails to parse.
            if block.memory_type == super::trace::TRACE_TYPE {
                continue;
            }
            if let Some(prefix) = extract_label_prefix(&block.label) {
                let score = self.retention_score(&block);
                groups
                    .entry((prefix, block.project.clone(), block.memory_type.clone()))
                    .or_default()
                    .push((score, block));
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
                    let ratio = similarity_ratio_thresholded(
                        &members[i].1.content,
                        &members[j].1.content,
                        similarity_threshold,
                    );
                    if ratio >= similarity_threshold {
                        if merge_content {
                            let Some(survivor) = self.get_block(&members[i].1.label)? else {
                                continue;
                            };
                            if !super::dedup::merge_fits(&survivor, &members[j].1) {
                                continue;
                            }
                            self.merge_into_survivor(&members[i].1.label, &members[j].1)?;
                            total_merged += 1;
                        } else {
                            let survivor_lines: HashSet<&str> =
                                members[i].1.content.split('\n').collect();
                            let has_unique = members[j]
                                .1
                                .content
                                .split('\n')
                                .any(|line| !survivor_lines.contains(line));
                            if has_unique {
                                continue;
                            }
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
            .ok_or_else(|| OpenkbError::NotFound(survivor_label.to_string()))?;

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
        // Keep the duplicate's own links, not just the content.
        for link in &duplicate.related_to {
            if !related.contains(link) {
                related.push(link.clone());
            }
        }
        related.push(serde_json::json!({
            "label": duplicate.label,
            "relation": "merged_from"
        }));

        let mut updated = survivor;
        updated.content = merged_content;
        updated.related_to = related;
        for tag in &duplicate.tags {
            if !updated.tags.contains(tag) {
                updated.tags.push(tag.clone());
            }
        }
        if updated.description.is_empty() {
            updated.description = duplicate.description.clone();
        }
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
            self.forget_label(&block.label)?;
            purged += 1;
        }

        Ok(purged)
    }

    // -----------------------------------------------------------------------
    // Auto-promote
    // -----------------------------------------------------------------------

    /// Auto-promote candidate blocks that meet 2 of 3 criteria:
    ///   - importance >= AUTO_PROMOTE_MIN_IMPORTANCE
    ///   - frequency >= AUTO_PROMOTE_MIN_FREQUENCY
    ///   - age >= AUTO_PROMOTE_MIN_AGE_DAYS
    ///
    /// If `dry_run` is true, evaluates but does not save promoted blocks.
    /// Returns an `AutoPromoteResult` with counts and which criteria were used.
    pub fn auto_promote(&self, dry_run: bool) -> Result<AutoPromoteResult> {
        let candidates = self.list_blocks(&ListFilters {
            include_archived: false,
            include_event_logs: true,
            ..Default::default()
        })?;

        let candidates: Vec<_> = candidates
            .into_iter()
            .filter(|b| b.durability == "candidate")
            .collect();

        let total_candidates = candidates.len();
        let mut promoted_count = 0;
        let mut criteria_used_set: Vec<String> = Vec::new();

        for block in &candidates {
            let meets_importance = block.importance >= AUTO_PROMOTE_MIN_IMPORTANCE;
            let meets_frequency = block.frequency >= AUTO_PROMOTE_MIN_FREQUENCY;

            // Age check: use created_at (when block was created; updated_at is
            // always overwritten to now by set_block).
            let meets_age = block
                .created_at
                .as_deref()
                .and_then(|ts| chrono::DateTime::parse_from_rfc3339(ts).ok())
                .map(|dt| {
                    let age = Utc::now() - dt.with_timezone(&Utc);
                    age >= chrono::Duration::days(AUTO_PROMOTE_MIN_AGE_DAYS)
                })
                .unwrap_or(false);

            let criteria_met = [meets_importance, meets_frequency, meets_age];
            let count = criteria_met.iter().filter(|&&x| x).count();

            if count >= 2 {
                if meets_importance && !criteria_used_set.contains(&"importance".to_string()) {
                    criteria_used_set.push("importance".to_string());
                }
                if meets_frequency && !criteria_used_set.contains(&"frequency".to_string()) {
                    criteria_used_set.push("frequency".to_string());
                }
                if meets_age && !criteria_used_set.contains(&"age".to_string()) {
                    criteria_used_set.push("age".to_string());
                }

                if !dry_run {
                    let mut promoted = block.clone();
                    promoted.durability = "durable".to_string();
                    self.set_block(&promoted)?;
                }
                promoted_count += 1;
            }
        }

        Ok(AutoPromoteResult {
            promoted_count,
            total_candidates,
            criteria_used: criteria_used_set,
        })
    }
}

// ---------------------------------------------------------------------------
// Auto-promote result type
// ---------------------------------------------------------------------------

/// Result of an auto-promote operation.
#[derive(Debug)]
pub struct AutoPromoteResult {
    /// Number of blocks promoted from candidate → durable.
    pub promoted_count: usize,
    /// Total number of candidate blocks evaluated.
    pub total_candidates: usize,
    /// Which criteria triggered promotions (e.g. ["importance", "frequency"]).
    pub criteria_used: Vec<String>,
}

#[cfg(test)]
mod auto_promote_tests {
    use super::*;
    use crate::memory_blocks::MemoryBlockStore;

    fn test_store() -> MemoryBlockStore {
        MemoryBlockStore::in_memory().expect("in-memory store should work")
    }

    #[test]
    fn auto_promote_empty_store_returns_zero() {
        let store = test_store();
        let result = store.auto_promote(false).unwrap();
        assert_eq!(result.promoted_count, 0);
        assert_eq!(result.total_candidates, 0);
    }

    #[test]
    fn auto_promote_promotes_block_meeting_all_three_criteria() {
        let store = test_store();
        let old_time = (Utc::now() - chrono::Duration::days(10)).to_rfc3339();
        let block = MemoryBlock {
            label: "test_high_importance".to_string(),
            content: "important content".to_string(),
            importance: 0.9,
            frequency: 5,
            durability: "candidate".to_string(),
            created_at: Some(old_time),
            ..MemoryBlock::default()
        };
        store.set_block(&block).unwrap();

        let result = store.auto_promote(false).unwrap();
        assert_eq!(result.promoted_count, 1);
        assert_eq!(result.total_candidates, 1);
        assert!(result.criteria_used.contains(&"importance".to_string()));
        assert!(result.criteria_used.contains(&"frequency".to_string()));
        assert!(result.criteria_used.contains(&"age".to_string()));

        let promoted = store.get_block("test_high_importance").unwrap().unwrap();
        assert_eq!(promoted.durability, "durable");
    }

    #[test]
    fn auto_promote_promotes_block_meeting_importance_and_frequency() {
        let store = test_store();
        let block = MemoryBlock {
            label: "test_imp_freq".to_string(),
            content: "content".to_string(),
            importance: 0.85,
            frequency: 4,
            durability: "candidate".to_string(),
            ..MemoryBlock::default()
        };
        store.set_block(&block).unwrap();

        let result = store.auto_promote(false).unwrap();
        assert_eq!(result.promoted_count, 1);
        assert!(result.criteria_used.contains(&"importance".to_string()));
        assert!(result.criteria_used.contains(&"frequency".to_string()));
    }

    #[test]
    fn auto_promote_promotes_block_meeting_importance_and_age() {
        let store = test_store();
        let old_time = (Utc::now() - chrono::Duration::days(10)).to_rfc3339();
        let block = MemoryBlock {
            label: "test_imp_age".to_string(),
            content: "content".to_string(),
            importance: 0.9,
            frequency: 1,
            durability: "candidate".to_string(),
            created_at: Some(old_time),
            ..MemoryBlock::default()
        };
        store.set_block(&block).unwrap();

        let result = store.auto_promote(false).unwrap();
        assert_eq!(result.promoted_count, 1);
        assert!(result.criteria_used.contains(&"importance".to_string()));
        assert!(result.criteria_used.contains(&"age".to_string()));
    }

    #[test]
    fn auto_promote_promotes_block_meeting_frequency_and_age() {
        let store = test_store();
        let old_time = (Utc::now() - chrono::Duration::days(10)).to_rfc3339();
        let block = MemoryBlock {
            label: "test_freq_age".to_string(),
            content: "content".to_string(),
            importance: 0.5,
            frequency: 5,
            durability: "candidate".to_string(),
            created_at: Some(old_time),
            ..MemoryBlock::default()
        };
        store.set_block(&block).unwrap();

        let result = store.auto_promote(false).unwrap();
        assert_eq!(result.promoted_count, 1);
        assert!(result.criteria_used.contains(&"frequency".to_string()));
        assert!(result.criteria_used.contains(&"age".to_string()));
    }

    #[test]
    fn auto_promote_does_not_promote_meeting_only_one_criterion() {
        let store = test_store();
        let block = MemoryBlock {
            label: "test_one_criterion".to_string(),
            content: "content".to_string(),
            importance: 0.9,
            frequency: 1,
            durability: "candidate".to_string(),
            ..MemoryBlock::default()
        };
        store.set_block(&block).unwrap();

        let result = store.auto_promote(false).unwrap();
        assert_eq!(result.promoted_count, 0);
        assert_eq!(result.total_candidates, 1);

        let block = store.get_block("test_one_criterion").unwrap().unwrap();
        assert_eq!(block.durability, "candidate");
    }

    #[test]
    fn auto_promote_does_not_promote_meeting_zero_criteria() {
        let store = test_store();
        let block = MemoryBlock {
            label: "test_zero".to_string(),
            content: "content".to_string(),
            importance: 0.3,
            frequency: 1,
            durability: "candidate".to_string(),
            ..MemoryBlock::default()
        };
        store.set_block(&block).unwrap();

        let result = store.auto_promote(false).unwrap();
        assert_eq!(result.promoted_count, 0);
    }

    #[test]
    fn auto_promote_dry_run_does_not_save() {
        let store = test_store();
        let old_time = (Utc::now() - chrono::Duration::days(10)).to_rfc3339();
        let block = MemoryBlock {
            label: "test_dry_run".to_string(),
            content: "content".to_string(),
            importance: 0.9,
            frequency: 5,
            durability: "candidate".to_string(),
            created_at: Some(old_time),
            ..MemoryBlock::default()
        };
        store.set_block(&block).unwrap();

        let result = store.auto_promote(true).unwrap();
        assert_eq!(result.promoted_count, 1);

        let block = store.get_block("test_dry_run").unwrap().unwrap();
        assert_eq!(block.durability, "candidate", "dry_run should not save");
    }

    #[test]
    fn auto_promote_skips_already_durable_blocks() {
        let store = test_store();
        let old_time = (Utc::now() - chrono::Duration::days(10)).to_rfc3339();
        let block = MemoryBlock {
            label: "test_already_durable".to_string(),
            content: "content".to_string(),
            importance: 0.9,
            frequency: 5,
            durability: "durable".to_string(),
            created_at: Some(old_time),
            ..MemoryBlock::default()
        };
        store.set_block(&block).unwrap();

        let result = store.auto_promote(false).unwrap();
        assert_eq!(result.promoted_count, 0);
        assert_eq!(result.total_candidates, 0);
    }

    #[test]
    fn auto_promote_skips_transient_blocks() {
        let store = test_store();
        let block = MemoryBlock {
            label: "test_transient".to_string(),
            content: "content".to_string(),
            importance: 0.9,
            frequency: 5,
            durability: "transient".to_string(),
            ..MemoryBlock::default()
        };
        store.set_block(&block).unwrap();

        let result = store.auto_promote(false).unwrap();
        assert_eq!(result.promoted_count, 0);
        assert_eq!(result.total_candidates, 0);
    }

    #[test]
    fn auto_promote_uses_created_at_fallback_for_age() {
        let store = test_store();
        let old_time = (Utc::now() - chrono::Duration::days(10)).to_rfc3339();
        let block = MemoryBlock {
            label: "test_created_fallback".to_string(),
            content: "content".to_string(),
            importance: 0.9,
            frequency: 1,
            durability: "candidate".to_string(),
            created_at: Some(old_time),
            updated_at: None,
            ..MemoryBlock::default()
        };
        store.set_block(&block).unwrap();

        let result = store.auto_promote(false).unwrap();
        assert_eq!(result.promoted_count, 1);
        assert!(result.criteria_used.contains(&"age".to_string()));
    }

    #[test]
    fn auto_promote_mixed_candidates_only_promotes_qualifying() {
        let store = test_store();

        let good = MemoryBlock {
            label: "good_candidate".to_string(),
            content: "content".to_string(),
            importance: 0.85,
            frequency: 4,
            durability: "candidate".to_string(),
            ..MemoryBlock::default()
        };
        store.set_block(&good).unwrap();

        let weak = MemoryBlock {
            label: "weak_candidate".to_string(),
            content: "content".to_string(),
            importance: 0.9,
            frequency: 1,
            durability: "candidate".to_string(),
            ..MemoryBlock::default()
        };
        store.set_block(&weak).unwrap();

        let old_time = (Utc::now() - chrono::Duration::days(10)).to_rfc3339();
        let old = MemoryBlock {
            label: "old_candidate".to_string(),
            content: "content".to_string(),
            importance: 0.4,
            frequency: 5,
            durability: "candidate".to_string(),
            created_at: Some(old_time),
            ..MemoryBlock::default()
        };
        store.set_block(&old).unwrap();

        let result = store.auto_promote(false).unwrap();
        assert_eq!(result.total_candidates, 3);
        assert_eq!(result.promoted_count, 2);

        assert_eq!(
            store
                .get_block("good_candidate")
                .unwrap()
                .unwrap()
                .durability,
            "durable"
        );
        assert_eq!(
            store
                .get_block("weak_candidate")
                .unwrap()
                .unwrap()
                .durability,
            "candidate"
        );
        assert_eq!(
            store
                .get_block("old_candidate")
                .unwrap()
                .unwrap()
                .durability,
            "durable"
        );
    }
}
