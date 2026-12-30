//! Data types for memory block storage.
//!
//! Contains all public structs used by the memory block system:
//! - `MemoryBlock` - A single memory block
//! - `ListFilters` - Filters for listing blocks
//! - `BlockUpdates` - Updates to apply to a block
//! - `ConsolidationResult` - Result of consolidation operation
//! - `RecallPack` - Sections of memory blocks for recall
//! - `RelatedBlock` - A related block reference
//! - `MemoryStats` - Memory health statistics

use std::collections::HashMap;

use crate::types::DEFAULT_BLOCK_LIMIT;

// ---------------------------------------------------------------------------
// MemoryBlock data structure
// ---------------------------------------------------------------------------

/// A single memory block stored in the database.
#[derive(Debug, Clone)]
pub struct MemoryBlock {
    pub label: String,
    pub content: String,
    pub description: String,
    pub scope: String,
    pub project: Option<String>,
    pub tags: Vec<String>,
    pub limit: i32,
    pub read_only: bool,
    pub importance: f64,
    pub frequency: u32,
    pub last_accessed: Option<String>,
    pub archived: bool,
    pub related_to: Vec<serde_json::Value>,
    pub memory_type: String,
    pub durability: String,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
    /// Expected future outcome or claim to verify.
    pub prediction: Option<String>,
    /// Deadline for verification (YYYY-MM-DD or RFC 3339; stored normalized as RFC 3339 UTC).
    pub verify_by: Option<String>,
    /// Observed outcome once verified; unset or "pending" means still open.
    pub outcome: Option<String>,
    /// Computed field, not stored in DB.
    pub decay_score: f64,
    /// Computed field: count of backlinks (incoming references).
    /// Populated during recall; not stored in DB.
    pub backlink_count: usize,
}

impl Default for MemoryBlock {
    fn default() -> Self {
        use crate::types::DEFAULT_IMPORTANCE;
        Self {
            label: String::new(),
            content: String::new(),
            description: String::new(),
            scope: "global".to_string(),
            project: None,
            tags: Vec::new(),
            limit: DEFAULT_BLOCK_LIMIT,
            read_only: false,
            importance: DEFAULT_IMPORTANCE,
            frequency: 0,
            last_accessed: None,
            archived: false,
            related_to: Vec::new(),
            memory_type: "general".to_string(),
            durability: "transient".to_string(),
            created_at: None,
            updated_at: None,
            prediction: None,
            verify_by: None,
            outcome: None,
            decay_score: 0.0,
            backlink_count: 0,
        }
    }
}

// ---------------------------------------------------------------------------
// Filter types
// ---------------------------------------------------------------------------

/// Filters for listing memory blocks.
#[derive(Debug, Default)]
pub struct ListFilters {
    pub scope: Option<String>,
    pub project: Option<String>,
    pub include_global: bool,
    pub tags: Option<Vec<String>>,
    pub include_archived: bool,
    pub memory_type: Option<String>,
    pub exclude_types: Option<Vec<String>>,
    pub include_event_logs: bool,
    pub limit: Option<usize>,
}

/// Updates to apply to a block's metadata.
#[derive(Debug, Default)]
pub struct BlockUpdates {
    pub scope: Option<String>,
    pub project: Option<Option<String>>,
    pub description: Option<String>,
    pub limit: Option<i32>,
    pub tags: Option<Vec<String>>,
    pub importance: Option<f64>,
    /// None = unchanged; Some("") clears the field.
    pub prediction: Option<String>,
    pub verify_by: Option<String>,
    pub outcome: Option<String>,
}

/// Result of a consolidation operation.
#[derive(Debug)]
pub struct ConsolidationResult {
    pub archived_count: usize,
    pub total_evaluated: usize,
    pub decay_threshold: f64,
    pub dedup_archived_count: usize,
    pub merge_count: usize,
    pub purged_count: usize,
    /// New `possible_duplicate` review edges from alias-name matching.
    pub review_flagged: usize,
    /// New `mentions` edges from recent blocks that name other blocks.
    pub links_added: usize,
}

/// A recall pack: sections of memory blocks for a given trigger.
pub type RecallPack = HashMap<String, Vec<MemoryBlock>>;

/// A related block reference.
#[derive(Debug)]
pub struct RelatedBlock {
    pub label: String,
    pub relation: String,
    pub direction: String,
}

/// Memory health statistics.
#[derive(Debug)]
pub struct MemoryStats {
    pub total: usize,
    pub active: usize,
    pub archived: usize,
    pub avg_importance: f64,
    pub avg_age_days: f64,
    pub top_patterns: Vec<(String, u32)>,
    pub capacity_entries_max: usize,
    pub capacity_entries_used: usize,
    pub capacity_bytes_max: usize,
    pub capacity_bytes_used: usize,
}
