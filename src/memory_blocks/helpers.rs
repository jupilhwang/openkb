//! Helper functions for memory block operations.
//!
//! Contains utility functions for:
//! - Label validation and prefix extraction
//! - Memory type inference
//! - Content truncation
//! - Similarity computation
//! - Filter cloning
//! - Row-to-block conversion

use chrono::{DateTime, NaiveDate, Utc};
use regex::Regex;

use crate::error::{OpenkbError, Result};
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
    static RE: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"^([A-Za-z][\w-]*?)_\d").expect("valid regex"));
    re.captures(label).map(|c| c[1].to_string())
}

/// Extract WikiLinks (`[[PageName]]` or `[[PageName|DisplayText]]`) from content.
///
/// Also parses external reference syntax:
/// - `#<number>` → `Wiki/Issue/<number>`
/// - `#PRD/<name>` → `Wiki/PRD/<name>`
/// - `#Arch/<name>` → `Wiki/Architecture/<name>`
///
/// Handles nested brackets by extracting only the outermost link.
/// Returns a list of `(full_label, relation)` pairs where full_label is `Wiki/...`.
/// Empty brackets `[[]]` and content without any links return an empty vec.
fn extract_standard_wiki_links(content: &str, results: &mut Vec<(String, String)>) {
    let bytes = content.as_bytes();
    let len = bytes.len();
    let mut i = 0;

    while i + 1 < len {
        if bytes[i] == b'[' && bytes[i + 1] == b'[' {
            let inner_start = i + 2;
            let mut depth = 1;
            let mut j = inner_start;

            // Scan forward tracking bracket nesting
            while j + 1 < len && depth > 0 {
                if bytes[j] == b'[' && bytes[j + 1] == b'[' {
                    depth += 1;
                    j += 2;
                } else if bytes[j] == b']' && bytes[j + 1] == b']' {
                    depth -= 1;
                    j += 2;
                } else {
                    j += 1;
                }
            }

            if depth == 0 {
                // j advanced past ]], so inner content is [inner_start .. j-2]
                let inner = &content[inner_start..j - 2];
                if !inner.is_empty() {
                    let (name, _display) = inner
                        .split_once('|')
                        .map(|(n, d)| (n.trim(), d.trim()))
                        .unwrap_or((inner.trim(), ""));
                    if !name.is_empty() {
                        results.push((format!("Wiki/{name}"), "references".to_string()));
                    }
                }
                i = j;
            } else {
                i = j.max(inner_start);
            }
        } else {
            i += 1;
        }
    }
}

fn extract_external_reference_links(content: &str, results: &mut Vec<(String, String)>) {
    let content_bytes = content.as_bytes();
    let content_len = content_bytes.len();
    let mut pos = 0;

    while pos < content_len {
        if content_bytes[pos] == b'#' {
            // Check that # is preceded by whitespace or is at position 0
            let at_start = pos == 0;
            let preceded_by_space = pos > 0
                && (content_bytes[pos - 1] == b' '
                    || content_bytes[pos - 1] == b'\n'
                    || content_bytes[pos - 1] == b'\t'
                    || content_bytes[pos - 1] == b'\r');

            if at_start || preceded_by_space {
                let after = pos + 1;
                if after < content_len {
                    // Try #Arch/ first (longest prefix wins)
                    if after + 5 <= content_len
                        && &content_bytes[after..after + 5] == b"Arch/"
                    {
                        let name_start = after + 5;
                        let mut name_end = name_start;
                        while name_end < content_len
                            && (content_bytes[name_end].is_ascii_alphanumeric()
                                || content_bytes[name_end] == b'_'
                                || content_bytes[name_end] == b'-')
                        {
                            name_end += 1;
                        }
                        if name_end > name_start {
                            let name = &content[name_start..name_end];
                            results.push((
                                format!("Wiki/Architecture/{name}"),
                                "references".to_string(),
                            ));
                        }
                        pos = if name_end > name_start {
                            name_end
                        } else {
                            after
                        };
                        continue;
                    }

                    // Try #PRD/ next
                    if after + 4 <= content_len
                        && &content_bytes[after..after + 4] == b"PRD/"
                    {
                        let name_start = after + 4;
                        let mut name_end = name_start;
                        while name_end < content_len
                            && (content_bytes[name_end].is_ascii_alphanumeric()
                                || content_bytes[name_end] == b'_'
                                || content_bytes[name_end] == b'-')
                        {
                            name_end += 1;
                        }
                        if name_end > name_start {
                            let name = &content[name_start..name_end];
                            results.push((
                                format!("Wiki/PRD/{name}"),
                                "references".to_string(),
                            ));
                        }
                        pos = if name_end > name_start {
                            name_end
                        } else {
                            after
                        };
                        continue;
                    }

                    // Try #<digits> (issue reference)
                    if content_bytes[after].is_ascii_digit() {
                        let mut num_end = after;
                        while num_end < content_len
                            && content_bytes[num_end].is_ascii_digit()
                        {
                            num_end += 1;
                        }
                        let num = &content[after..num_end];
                        results.push((
                            format!("Wiki/Issue/{num}"),
                            "references".to_string(),
                        ));
                        pos = num_end;
                        continue;
                    }
                }
            }
        }
        pos += 1;
    }
}

pub(crate) fn extract_wiki_links(content: &str) -> Vec<(String, String)> {
    if content.is_empty() {
        return Vec::new();
    }

    let mut results = Vec::new();
    extract_standard_wiki_links(content, &mut results);
    extract_external_reference_links(content, &mut results);
    results
}

/// Validate that a label is safe for use.
pub(crate) fn validate_label(label: &str) -> Result<()> {
    if label.is_empty() || label.trim().is_empty() {
        return Err(OpenkbError::MemoryBlock("Label cannot be empty".into()));
    }
    // Wiki namespace labels may use forward slashes for hierarchy
    if label.starts_with("Wiki/") {
        if label.contains('\\') || label.contains("..") {
            return Err(OpenkbError::MemoryBlock(format!(
                "Label '{label}' contains invalid characters (\\, or ..)"
            )));
        }
    } else if label.contains('/') || label.contains('\\') || label.contains("..") {
        return Err(OpenkbError::MemoryBlock(format!(
            "Label '{label}' contains invalid characters (/, \\, or ..)"
        )));
    }
    if label.starts_with('.') {
        return Err(OpenkbError::MemoryBlock(format!(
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

/// Compute similarity ratio between two strings.
///
/// Uses normalized Damerau-Levenshtein distance from the `strsim` crate
/// as a replacement for Python's `SequenceMatcher.ratio()`.
#[cfg(test)]
pub(crate) fn similarity_ratio(a: &str, b: &str) -> f64 {
    similarity_ratio_thresholded(a, b, 0.0)
}

/// Compute similarity ratio with a caller-supplied threshold, applying a
/// length-based early exit: the minimum possible edit distance is
/// `|len(a) - len(b)|`, so if that alone exceeds `(1 - threshold) * max_len`
/// the ratio can never reach `threshold` and we return 0 without computing
/// the full Damerau-Levenshtein distance.
pub(crate) fn similarity_ratio_thresholded(a: &str, b: &str, threshold: f64) -> f64 {
    debug_assert!((0.0..=1.0).contains(&threshold), "threshold must be in [0, 1]");
    // strsim normalizes by character count, so the guard must too — byte
    // lengths would wrongly early-exit multi-byte UTF-8 strings.
    let ca = a.chars().count();
    let cb = b.chars().count();
    let max_len = ca.max(cb) as f64;
    let len_gap = (ca as isize - cb as isize).unsigned_abs() as f64;
    if len_gap > (1.0 - threshold) * max_len {
        return 0.0;
    }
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
// Verification helpers
// ---------------------------------------------------------------------------

/// Trim verification text; empty strings become unset.
pub(crate) fn normalize_optional_text(raw: Option<&str>) -> Option<String> {
    raw.map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn parse_verify_by(raw: &str) -> Option<DateTime<Utc>> {
    if let Ok(dt) = DateTime::parse_from_rfc3339(raw) {
        return Some(dt.with_timezone(&Utc));
    }
    let date = NaiveDate::parse_from_str(raw, "%Y-%m-%d").ok()?;
    let end_of_day = date.and_hms_opt(23, 59, 59)?;
    Some(end_of_day.and_utc())
}

/// Parse verification deadline (YYYY-MM-DD means end of that day UTC) and normalize to RFC 3339 UTC.
pub(crate) fn normalize_verify_by(raw: Option<&str>) -> Result<Option<String>> {
    let Some(trimmed) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    let parsed = parse_verify_by(trimmed).ok_or_else(|| {
        OpenkbError::MemoryBlock(format!(
            "Invalid verify_by '{trimmed}': use YYYY-MM-DD or an RFC 3339 timestamp"
        ))
    })?;
    Ok(Some(parsed.to_rfc3339()))
}

/// Unset, empty, or "pending" outcome means the prediction is still open.
pub(crate) fn is_verification_pending(outcome: Option<&str>) -> bool {
    match outcome.map(str::trim) {
        None | Some("") => true,
        Some(s) => s.eq_ignore_ascii_case("pending"),
    }
}

pub(crate) fn is_verification_due(
    verify_by: Option<&str>,
    outcome: Option<&str>,
    now: DateTime<Utc>,
) -> bool {
    if !is_verification_pending(outcome) {
        return false;
    }
    verify_by
        .and_then(parse_verify_by)
        .is_some_and(|deadline| deadline <= now)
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
        prediction: row.get("prediction").unwrap_or(None),
        verify_by: row.get("verify_by").unwrap_or(None),
        outcome: row.get("outcome").unwrap_or(None),
        decay_score: 0.0,
        backlink_count: 0,
    })
}
