//! Formatting helpers for MCP server output.
//!
//! These functions format memory blocks and status messages
//! to match the expected Python output format.

use crate::memory_blocks::MemoryBlock;
use crate::types::PREVIEW_MAX_CHARS;

/// Format a status message with emoji, action, and summary.
pub fn status(emoji: &str, action: &str, summary: &str) -> String {
    format!("{emoji} {action}: {summary}")
}

/// Truncate text to max_chars with ellipsis if needed.
pub fn preview(text: &str, max_chars: usize) -> String {
    if text.len() <= max_chars {
        return text.to_string();
    }
    // Find the nearest char boundary at or before max_chars
    let mut end = max_chars;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}...", &text[..end])
}

/// Format related_to array as a comma-separated string.
pub fn format_related_to(related_to: &[serde_json::Value]) -> String {
    related_to
        .iter()
        .filter_map(|r| {
            let label = r.get("label")?.as_str()?;
            let relation = r.get("relation")?.as_str()?;
            Some(format!("{label} ({relation})"))
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn push_verification_lines(lines: &mut Vec<String>, block: &MemoryBlock) {
    if let Some(ref p) = block.prediction {
        lines.push(format!("**Prediction**: {p}"));
    }
    if let Some(ref v) = block.verify_by {
        lines.push(format!("**Verify by**: {v}"));
    }
    if let Some(ref o) = block.outcome {
        lines.push(format!("**Outcome**: {o}"));
    }
}

/// Format a memory block for display (without decay score).
pub fn format_memory_block(block: &MemoryBlock) -> String {
    let chars_used = block.content.len();
    let ro_flag = if block.read_only { " [read-only]" } else { "" };
    let mut lines = vec![format!("### {} [{}]{}", block.label, block.scope, ro_flag)];
    if !block.description.is_empty() {
        lines.push(format!("**Description**: {}", block.description));
    }
    if !block.tags.is_empty() {
        lines.push(format!("**Tags**: {}", block.tags.join(", ")));
    }
    push_verification_lines(&mut lines, block);
    if !block.related_to.is_empty() {
        lines.push(format!(
            "**Related**: {}",
            format_related_to(&block.related_to)
        ));
    }
    lines.push(format!("**Size**: {}/{} chars", chars_used, block.limit));
    lines.push(format!(
        "\n> {}",
        preview(&block.content, PREVIEW_MAX_CHARS)
    ));
    lines.join("\n")
}

/// Format a memory block with decay score for display.
pub fn format_memory_block_with_decay(block: &MemoryBlock) -> String {
    let chars_used = block.content.len();
    let ro_flag = if block.read_only { " [read-only]" } else { "" };
    let mut lines = vec![format!("### {} [{}]{}", block.label, block.scope, ro_flag)];
    if !block.description.is_empty() {
        lines.push(format!("**Description**: {}", block.description));
    }
    if !block.tags.is_empty() {
        lines.push(format!("**Tags**: {}", block.tags.join(", ")));
    }
    push_verification_lines(&mut lines, block);
    if !block.related_to.is_empty() {
        lines.push(format!(
            "**Related**: {}",
            format_related_to(&block.related_to)
        ));
    }
    lines.push(format!("**Size**: {}/{} chars", chars_used, block.limit));
    lines.push(format!("**Decay Score**: {:.4}", block.decay_score));
    lines.push(format!(
        "\n> {}",
        preview(&block.content, PREVIEW_MAX_CHARS)
    ));
    lines.join("\n")
}

/// Format a list of matched blocks for display.
pub fn format_matched_blocks(matched: &[MemoryBlock], decay_aware: bool) -> String {
    matched
        .iter()
        .map(|b| {
            if decay_aware {
                format_memory_block_with_decay(b)
            } else {
                format_memory_block(b)
            }
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}
