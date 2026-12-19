//! Shared helpers for memory action handlers.

use crate::memory_blocks::MemoryBlock;
use serde_json::json;

/// Convert a `MemoryBlock` to a JSON value for structured output.
pub fn block_to_json(block: &MemoryBlock) -> serde_json::Value {
    json!({
        "label": block.label,
        "content": block.content,
        "description": block.description,
        "scope": block.scope,
        "project": block.project,
        "tags": block.tags,
        "importance": block.importance,
        "memory_type": block.memory_type,
        "durability": block.durability,
        "prediction": block.prediction,
        "verify_by": block.verify_by,
        "outcome": block.outcome,
        "frequency": block.frequency,
        "archived": block.archived,
        "created_at": block.created_at,
        "updated_at": block.updated_at,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn block_to_json_includes_all_fields() {
        let block = MemoryBlock {
            label: "test".to_string(),
            content: "content".to_string(),
            description: "desc".to_string(),
            scope: "global".to_string(),
            project: Some("proj".to_string()),
            tags: vec!["t1".to_string()],
            importance: 0.7,
            memory_type: "general".to_string(),
            durability: "transient".to_string(),
            ..MemoryBlock::default()
        };
        let json_val = block_to_json(&block);
        assert_eq!(json_val["label"], "test");
        assert_eq!(json_val["content"], "content");
        assert_eq!(json_val["project"], "proj");
        assert_eq!(json_val["importance"], 0.7);
        assert!(json_val.as_object().unwrap().contains_key("prediction"));
        assert!(json_val.as_object().unwrap().contains_key("verify_by"));
        assert!(json_val.as_object().unwrap().contains_key("outcome"));
    }
}
