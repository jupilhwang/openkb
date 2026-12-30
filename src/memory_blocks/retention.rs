//! Retention scoring, frequency tracking, and archival management.
//!
//! Contains methods for:
//! - Frequency tracking and auto-escalation
//! - Retention and decay score computation
//! - Block archival and unarchival
//! - Capacity enforcement

use chrono::Utc;
use rusqlite::params;

use crate::error::Result;
use crate::types::{FREQ_BONUS_CAP, FREQ_DIVISOR, IMPORTANCE_CAP, IMPORTANCE_ESCALATION};

use super::helpers::{compute_recency_factor, validate_label};
use super::schema::PROTECTED_TAGS;
use super::types::{ListFilters, MemoryBlock};
use super::MemoryBlockStore;

impl MemoryBlockStore {
    // -----------------------------------------------------------------------
    // Frequency & access tracking
    // -----------------------------------------------------------------------

    /// Increment access frequency and update last_accessed timestamp.
    pub fn increment_frequency(&self, label: &str) -> Result<()> {
        validate_label(label)?;
        let now = Utc::now().to_rfc3339();
        self.conn.execute(
            "UPDATE memory_blocks SET frequency = frequency + 1, last_accessed = ?1 WHERE label = ?2",
            params![now, label],
        )?;
        self.auto_escalate_importance(label)?;
        Ok(())
    }

    /// Auto-bump importance when frequency exactly crosses a threshold.
    pub(crate) fn auto_escalate_importance(&self, label: &str) -> Result<()> {
        let mut stmt = self
            .conn
            .prepare("SELECT frequency, importance FROM memory_blocks WHERE label = ?1")?;
        let result: Option<(u32, f64)> = stmt
            .query_row(params![label], |row| {
                Ok((row.get::<_, u32>(0)?, row.get::<_, f64>(1)?))
            })
            .ok();

        if let Some((freq, current)) = result {
            for &(threshold, bump) in IMPORTANCE_ESCALATION {
                if freq == threshold {
                    let new_importance = (current + bump).min(IMPORTANCE_CAP);
                    if new_importance > current {
                        self.conn.execute(
                            "UPDATE memory_blocks SET importance = ?1 WHERE label = ?2",
                            params![new_importance, label],
                        )?;
                    }
                    break;
                }
            }
        }
        Ok(())
    }

    // -----------------------------------------------------------------------
    // Retention & decay scoring
    // -----------------------------------------------------------------------

    /// Compute retention score for a block.
    ///
    /// `retention = importance * exp(-DECAY_LAMBDA * age_days) + min(frequency / FREQ_DIVISOR, FREQ_BONUS_CAP)`
    /// where age_days uses last_accessed if present, else created_at.
    pub fn retention_score(&self, block: &MemoryBlock) -> f64 {
        let recency_ref = block
            .last_accessed
            .as_deref()
            .or(block.created_at.as_deref());
        let recency_factor = compute_recency_factor(recency_ref);
        let freq_bonus = (block.frequency as f64 / FREQ_DIVISOR).min(FREQ_BONUS_CAP);
        block.importance * recency_factor + freq_bonus
    }

    /// Compute decay score: `importance * exp(-DECAY_LAMBDA * age_days)`.
    pub fn decay_score(&self, block: &MemoryBlock) -> f64 {
        let recency_factor = compute_recency_factor(block.created_at.as_deref());
        block.importance * recency_factor
    }

    // -----------------------------------------------------------------------
    // Archival
    // -----------------------------------------------------------------------

    /// Archive a block (set archived=1, record archived_at).
    pub fn archive_block(&self, label: &str) -> Result<()> {
        validate_label(label)?;
        if self.get_block(label)?.is_some_and(|b| b.read_only) {
            return Err(crate::error::OpenkbError::ReadOnly(label.to_string()));
        }
        let now = Utc::now().to_rfc3339();
        self.conn.execute(
            "UPDATE memory_blocks SET archived = 1, archived_at = ?1 WHERE label = ?2",
            params![now, label],
        )?;
        Ok(())
    }

    /// Unarchive a block (set archived=0, clear archived_at, reset last_accessed).
    pub fn unarchive_block(&self, label: &str) -> Result<Option<MemoryBlock>> {
        validate_label(label)?;
        let block = self.get_block(label)?;
        match block {
            None => Ok(None),
            Some(b) if b.read_only => Err(crate::error::OpenkbError::ReadOnly(label.to_string())),
            Some(b) if !b.archived => Ok(None),
            Some(_) => {
                let now = Utc::now().to_rfc3339();
                self.conn.execute(
                    "UPDATE memory_blocks SET archived = 0, archived_at = NULL, \
                     last_accessed = ?1 WHERE label = ?2",
                    params![now, label],
                )?;
                self.get_block(label)
            }
        }
    }

    /// Check if a block is protected from automatic archival.
    pub(crate) fn is_protected(&self, block: &MemoryBlock) -> bool {
        if block.read_only {
            return true;
        }
        if block.durability == "durable" {
            return true;
        }
        block
            .tags
            .iter()
            .any(|t| PROTECTED_TAGS.contains(&t.as_str()))
    }

    // -----------------------------------------------------------------------
    // Capacity enforcement
    // -----------------------------------------------------------------------

    /// Archive lowest-retention active blocks until under capacity limits.
    pub fn enforce_capacity(&self) -> Result<usize> {
        let all_active = self.list_blocks(&ListFilters {
            include_archived: false,
            include_event_logs: true,
            ..Default::default()
        })?;

        let active_count = all_active.len();
        let total_bytes: usize = all_active.iter().map(|b| b.content.len()).sum();

        if active_count <= self.max_entries && total_bytes <= self.max_bytes {
            return Ok(0);
        }

        // Build scored list of archivable blocks
        let mut scored: Vec<(f64, String, usize)> = Vec::new();
        for block in &all_active {
            if self.is_protected(block) {
                continue;
            }
            let score = self.retention_score(block);
            scored.push((score, block.label.clone(), block.content.len()));
        }

        // Sort by retention ascending (lowest first = archive first)
        scored.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));

        let mut archived_count = 0;
        let mut current_count = active_count;
        let mut current_bytes = total_bytes;

        for (_score, label, content_len) in &scored {
            if current_count <= self.max_entries && current_bytes <= self.max_bytes {
                break;
            }
            self.archive_block(label)?;
            archived_count += 1;
            current_count -= 1;
            current_bytes -= content_len;
        }

        Ok(archived_count)
    }
}
