//! Helper functions for memory block operations.
//!
//! Contains utility functions for:
//! - Label validation and prefix extraction
//! - Memory type inference
//! - Content truncation
//! - Similarity computation
//! - Filter cloning
//! - Row-to-block conversion

use chrono::{DateTime, Utc};
use regex::Regex;

use crate::error::{RememError, Result};
use crate::types::{DECAY_LAMBDA, DEFAULT_BLOCK_LIMIT, DEFAULT_IMPORTANCE};

use super::types::{ListFilters, MemoryBlock};

// ---------------------------------------------------------------------------
// Label utilities
// ---------------------------------------------------------------------------

/// Label prefix → memory type mapping for inference.
const LABEL_PREFIX_TO_TYPE: &[(&str, &str)] = &[
    ("ErrorPattern", "error-pattern"),
    ("Reflexion", "reflexion"),
    ("SessionSnapshot", "session-snapshot"),
    ("UserPreference", "user-preference"),
    ("UserPref", "user-preference"),
    ("EventLog", "event-log"),
];

/// Infer memory type from label prefix or tags.
pub(crate) fn infer_memory_type(label: &str, tags: &[String]) -> String {
    for (prefix, mtype) in LABEL_PREFIX_TO_TYPE {
        if label.starts_with(&format!("{prefix}_")) || label == *prefix {
            return mtype.to_string();
        }
    }
    if tags.contains(&"event-log".to_string()) {
        return "event-log".to_string();
    }
    "general".to_string()
}

/// Extract the semantic prefix from a timestamped label.
///
/// Returns the prefix (e.g., "ErrorPattern" from "ErrorPattern_2603281000_login")
/// or None if no recognized prefix pattern.
pub(crate) fn extract_label_prefix(label: &str) -> Option<String> {
    let re = Regex::new(r"^([A-Za-z][\w-]*?)_\d").ok()?;
    re.captures(label).map(|c| c[1].to_string())
}

/// Validate that a label is safe for use.
pub(crate) fn validate_label(label: &str) -> Result<()> {
    if label.is_empty() || label.trim().is_empty() {
        return Err(RememError::MemoryBlock("Label cannot be empty".into()));
    }
    if label.contains('/') || label.contains('\\') || label.contains("..") {
        return Err(RememError::MemoryBlock(format!(
            "Label '{label}' contains invalid characters (/, \\, or ..)"
        )));
    }
    if label.starts_with('.') {
        return Err(RememError::MemoryBlock(format!(
            "Label '{label}' cannot start with a dot"
        )));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Scoring helpers
// ---------------------------------------------------------------------------

/// Compute recency factor: exp(-DECAY_LAMBDA * age_days).
pub(crate) fn compute_recency_factor(timestamp: Option<&str>) -> f64 {
    let Some(ts) = timestamp else {
        return 1.0;
    };
    match DateTime::parse_from_rfc3339(ts) {
        Ok(dt) => {
            let age_days =
                (Utc::now() - dt.with_timezone(&Utc)).num_seconds().max(0) as f64 / 86400.0;
            (-DECAY_LAMBDA * age_days).exp()
        }
        Err(_) => 1.0,
    }
}

// ---------------------------------------------------------------------------
// Content helpers
// ---------------------------------------------------------------------------

/// Truncate content to the block's character limit.
pub(crate) fn truncate_to_limit(content: &str, limit: i32) -> String {
    let limit = limit.max(0) as usize;
    if content.len() <= limit {
        return content.to_string();
    }
    // Find the nearest char boundary at or before limit
    let mut end = limit;
    while end > 0 && !content.is_char_boundary(end) {
        end -= 1;
    }
    content[..end].to_string()
}

/// Compute line-based similarity ratio between two strings.
///
/// Uses normalized Damerau-Levenshtein distance from the `strsim` crate
/// as a replacement for Python's `SequenceMatcher.ratio()`.
pub(crate) fn similarity_ratio(a: &str, b: &str) -> f64 {
    strsim::normalized_damerau_levenshtein(a, b)
}

// ---------------------------------------------------------------------------
// Filter helpers
// ---------------------------------------------------------------------------

/// Clone base filter fields for recall pack construction.
pub(crate) fn clone_base_filters(base: &ListFilters) -> ListFilters {
    ListFilters {
        scope: base.scope.clone(),
        project: base.project.clone(),
        include_global: base.include_global,
        limit: base.limit,
        include_event_logs: base.include_event_logs,
        ..Default::default()
    }
}

// ---------------------------------------------------------------------------
// Row conversion
// ---------------------------------------------------------------------------

/// Convert a SQLite row to a MemoryBlock.
///
/// Uses column names for robustness against schema migration ordering.
pub(crate) fn row_to_block(row: &rusqlite::Row) -> rusqlite::Result<MemoryBlock> {
    let tags_raw: String = row
        .get::<_, String>("tags")
        .unwrap_or_else(|_| "[]".to_string());
    let tags: Vec<String> = serde_json::from_str(&tags_raw).unwrap_or_default();

    let related_raw: Option<String> = row.get("related_to").unwrap_or(None);
    let related_to: Vec<serde_json::Value> = related_raw
        .as_deref()
        .and_then(|s| serde_json::from_str(s).ok())
        .unwrap_or_default();

    Ok(MemoryBlock {
        label: row.get("label")?,
        content: row.get("content")?,
        description: row.get::<_, String>("description").unwrap_or_default(),
        scope: row
            .get::<_, String>("scope")
            .unwrap_or_else(|_| "global".to_string()),
        project: row.get("project").unwrap_or(None),
        tags,
        limit: row.get::<_, i32>("limit").unwrap_or(DEFAULT_BLOCK_LIMIT),
        read_only: row.get::<_, i32>("read_only").unwrap_or(0) != 0,
        created_at: row.get("created_at").unwrap_or(None),
        updated_at: row.get("updated_at").unwrap_or(None),
        importance: row
            .get::<_, f64>("importance")
            .unwrap_or(DEFAULT_IMPORTANCE),
        frequency: row.get::<_, u32>("frequency").unwrap_or(0),
        last_accessed: row.get("last_accessed").unwrap_or(None),
        archived: row.get::<_, i32>("archived").unwrap_or(0) != 0,
        related_to,
        memory_type: row
            .get::<_, String>("memory_type")
            .unwrap_or_else(|_| "general".to_string()),
        durability: row
            .get::<_, String>("durability")
            .unwrap_or_else(|_| "transient".to_string()),
        decay_score: 0.0,
    })
}
