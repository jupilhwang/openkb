//! Memory action handlers — basic CRUD operations.
//!
//! Handles get, set, delete, list, search, update, and replace actions.

use serde_json::json;

use crate::cli::common;
use crate::cli::formatter;
use crate::memory_blocks::{BlockUpdates, ListFilters, MemoryBlock, MemoryBlockStore};
use crate::types::{DEFAULT_IMPORTANCE, PREVIEW_MAX_CHARS};

use super::helpers::block_to_json;

pub fn handle_get(store: &MemoryBlockStore, label: &str, json_output: bool) -> anyhow::Result<()> {
    let block = store
        .get_block(label)?
        .ok_or_else(|| anyhow::anyhow!("memory block not found: '{label}'"))?;
    store.increment_frequency(label)?;

    if json_output {
        formatter::print_json(&block_to_json(&block));
    } else {
        let mut lines = vec![format!("### {} [{}]", block.label, block.scope)];
        if !block.description.is_empty() {
            lines.push(format!("Description: {}", block.description));
        }
        if !block.tags.is_empty() {
            lines.push(format!("Tags: {}", block.tags.join(", ")));
        }
        if let Some(ref p) = block.prediction {
            lines.push(format!("Prediction: {p}"));
        }
        if let Some(ref v) = block.verify_by {
            lines.push(format!("Verify by: {v}"));
        }
        if let Some(ref o) = block.outcome {
            lines.push(format!("Outcome: {o}"));
        }
        lines.push(format!(
            "Size: {}/{} chars",
            block.content.chars().count(),
            block.limit
        ));
        lines.push(String::new());
        lines.push(if block.content.is_empty() {
            "(empty)".to_string()
        } else {
            block.content.clone()
        });
        formatter::print_text(&lines.join("\n"));
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub fn handle_set(
    store: &MemoryBlockStore,
    label: &str,
    content: &str,
    description: Option<&str>,
    scope: Option<&str>,
    project: Option<&str>,
    tags_raw: Option<&str>,
    importance: Option<f64>,
    memory_type: Option<&str>,
    durability: Option<&str>,
    prediction: Option<&str>,
    verify_by: Option<&str>,
    outcome: Option<&str>,
    related_to_raw: Option<&str>,
    json_output: bool,
) -> anyhow::Result<()> {
    let tags = common::parse_tags(tags_raw)?;
    let related_to = common::parse_related_to(related_to_raw)?;
    let resolved_scope = match scope {
        Some("all") | None => "global",
        Some(s) => s,
    };

    let mut block = MemoryBlock {
        label: label.to_string(),
        content: content.to_string(),
        description: description.unwrap_or("").to_string(),
        scope: resolved_scope.to_string(),
        project: project.map(|s| s.to_string()),
        importance: importance.unwrap_or(DEFAULT_IMPORTANCE),
        ..MemoryBlock::default()
    };

    if let Some(t) = tags {
        block.tags = t;
    }
    if let Some(mt) = memory_type {
        block.memory_type = mt.to_string();
    }
    if let Some(d) = durability {
        block.durability = d.to_string();
    }
    if let Some(v) = prediction {
        block.prediction = Some(v.to_string());
    }
    if let Some(v) = verify_by {
        block.verify_by = Some(v.to_string());
    }
    if let Some(v) = outcome {
        block.outcome = Some(v.to_string());
    }
    if let Some(rels) = related_to {
        block.related_to = rels;
    }

    let msg = match store
        .write_with_lexical_dedup(&block, crate::memory_blocks::DedupConfig::load().thresholds)?
    {
        crate::memory_blocks::WriteOutcome::Merged { into, score } => format!(
            "Merged: '{label}' duplicates '{into}' (similarity {score:.2}); folded in, no new block"
        ),
        outcome => {
            let mut msg = format!(
                "Saved: memory block '{}' ({}/{} chars)",
                label,
                content.chars().count(),
                block.limit
            );
            if let crate::memory_blocks::WriteOutcome::Review { with, score } = outcome {
                msg.push_str(&format!(
                    "\nPossible duplicate of '{with}' (similarity {score:.2}); queued for review"
                ));
            }
            msg
        }
    };
    if json_output {
        formatter::print_json(&json!({"status": "ok", "result": msg}));
    } else {
        formatter::print_text(&msg);
    }
    Ok(())
}

pub fn handle_delete(
    store: &MemoryBlockStore,
    label: &str,
    json_output: bool,
) -> anyhow::Result<()> {
    store.delete_block(label)?;
    let msg = format!("Deleted: memory block '{label}'");
    if json_output {
        formatter::print_json(&json!({"status": "ok", "result": msg}));
    } else {
        formatter::print_text(&msg);
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub fn handle_list(
    store: &MemoryBlockStore,
    scope: &str,
    project: Option<&str>,
    tags_raw: Option<&str>,
    memory_type: Option<&str>,
    limit: Option<usize>,
    include_archived: bool,
    decay_aware: bool,
    min_importance: Option<f64>,
    json_output: bool,
) -> anyhow::Result<()> {
    let tags = common::parse_tags(tags_raw)?;
    let filters = ListFilters {
        scope: Some(scope.to_string()),
        project: project.map(|s| s.to_string()),
        include_global: project.is_some(),
        tags,
        include_archived,
        memory_type: memory_type.map(|s| s.to_string()),
        limit,
        ..Default::default()
    };

    let mut blocks = store.list_blocks(&filters)?;
    if let Some(min) = min_importance {
        blocks.retain(|b| b.importance >= min);
    }
    if decay_aware {
        blocks.sort_by(|a, b| {
            store
                .decay_score(b)
                .partial_cmp(&store.decay_score(a))
                .unwrap_or(std::cmp::Ordering::Equal)
        });
    }
    if blocks.is_empty() {
        let msg = "No memory blocks found.";
        if json_output {
            formatter::print_json(&json!({"status": "ok", "result": msg}));
        } else {
            formatter::print_text(msg);
        }
        return Ok(());
    }

    if json_output {
        let items: Vec<serde_json::Value> = blocks.iter().map(block_to_json).collect();
        formatter::print_json(&json!({"status": "ok", "result": items}));
    } else {
        let lines: Vec<String> = blocks
            .iter()
            .map(|b| {
                format!(
                    "- {} [{}] ({} chars): {}",
                    b.label,
                    b.scope,
                    b.content.chars().count(),
                    common::preview(&b.content, PREVIEW_MAX_CHARS)
                )
            })
            .collect();
        formatter::print_text(&lines.join("\n"));
    }
    Ok(())
}

pub fn handle_search(
    store: &MemoryBlockStore,
    query: &str,
    limit: usize,
    json_output: bool,
) -> anyhow::Result<()> {
    let blocks = store.list_blocks(&ListFilters::default())?;
    let query_lower = query.to_lowercase();
    let matched: Vec<&MemoryBlock> = blocks
        .iter()
        .filter(|b| {
            b.content.to_lowercase().contains(&query_lower)
                || b.label.to_lowercase().contains(&query_lower)
        })
        .take(limit)
        .collect();

    if matched.is_empty() {
        let msg = format!("No memory blocks matching '{query}'");
        if json_output {
            formatter::print_json(&json!({"status": "ok", "result": msg}));
        } else {
            formatter::print_text(&msg);
        }
        return Ok(());
    }

    if json_output {
        let items: Vec<serde_json::Value> = matched.iter().map(|b| block_to_json(b)).collect();
        formatter::print_json(&json!({"status": "ok", "result": items}));
    } else {
        let lines: Vec<String> = matched
            .iter()
            .map(|b| {
                format!(
                    "- {}: {}",
                    b.label,
                    common::preview(&b.content, PREVIEW_MAX_CHARS)
                )
            })
            .collect();
        formatter::print_text(&lines.join("\n"));
    }
    Ok(())
}

pub fn handle_update(
    store: &MemoryBlockStore,
    label: &str,
    content: Option<&str>,
    tags_raw: Option<&str>,
    description: Option<&str>,
    prediction: Option<&str>,
    verify_by: Option<&str>,
    outcome: Option<&str>,
    archived: Option<bool>,
    importance: Option<f64>,
    json_output: bool,
) -> anyhow::Result<()> {
    let tags = common::parse_tags(tags_raw)?;

    if let Some(new_content) = content {
        let existing = store
            .get_block(label)?
            .ok_or_else(|| anyhow::anyhow!("memory block not found: '{label}'"))?;
        let combined = format!("{}\n{}", existing.content, new_content);
        let mut updated = existing.clone();
        updated.content = combined;
        if let Some(desc) = description {
            updated.description = desc.to_string();
        }
        if let Some(t) = tags {
            updated.tags = t;
        }
        if let Some(v) = prediction {
            updated.prediction = Some(v.to_string());
        }
        if let Some(v) = verify_by {
            updated.verify_by = Some(v.to_string());
        }
        if let Some(v) = outcome {
            updated.outcome = Some(v.to_string());
        }
        if let Some(v) = importance {
            updated.importance = v;
        }
        store.set_block(&updated)?;
    } else {
        let updates = BlockUpdates {
            description: description.map(|s| s.to_string()),
            tags,
            prediction: prediction.map(|s| s.to_string()),
            verify_by: verify_by.map(|s| s.to_string()),
            outcome: outcome.map(|s| s.to_string()),
            importance,
            ..Default::default()
        };
        store.update_block(label, &updates)?;
    }
    match archived {
        Some(true) => store.archive_block(label)?,
        Some(false) => {
            store.unarchive_block(label)?;
        }
        None => {}
    }

    let msg = format!("Updated: memory block '{label}'");
    if json_output {
        formatter::print_json(&json!({"status": "ok", "result": msg}));
    } else {
        formatter::print_text(&msg);
    }
    Ok(())
}

pub fn handle_replace(
    store: &MemoryBlockStore,
    label: &str,
    old_str: &str,
    new_str: &str,
    json_output: bool,
) -> anyhow::Result<()> {
    store.replace_content(label, old_str, new_str)?;
    let msg = format!("Updated: memory block '{label}'");
    if json_output {
        formatter::print_json(&json!({"status": "ok", "result": msg}));
    } else {
        formatter::print_text(&msg);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory_blocks::MemoryBlockStore;

    fn test_store() -> MemoryBlockStore {
        MemoryBlockStore::in_memory().expect("in-memory store should work")
    }

    #[test]
    fn get_returns_error_for_missing_block() {
        let store = test_store();
        let result = handle_get(&store, "nonexistent", false);
        assert!(result.is_err());
        let err_msg = result.unwrap_err().to_string();
        assert!(err_msg.contains("not found"), "got: {err_msg}");
    }

    #[test]
    fn set_creates_block() {
        let store = test_store();
        handle_set(
            &store,
            "new_block",
            "content here",
            Some("desc"),
            Some("global"),
            None,
            None,
            Some(0.8),
            Some("general"),
            Some("transient"),
            None,
            None,
            None,
            None,
            false,
        )
        .unwrap();

        let block = store.get_block("new_block").unwrap().unwrap();
        assert_eq!(block.content, "content here");
        assert_eq!(block.description, "desc");
        assert!((block.importance - 0.8).abs() < f64::EPSILON);
    }

    #[test]
    fn set_with_tags_json() {
        let store = test_store();
        handle_set(
            &store,
            "tagged",
            "content",
            None,
            None,
            None,
            Some(r#"["tag1","tag2"]"#),
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            false,
        )
        .unwrap();

        let block = store.get_block("tagged").unwrap().unwrap();
        assert_eq!(block.tags, vec!["tag1", "tag2"]);
    }

    #[test]
    fn set_invalid_tags_returns_error() {
        let store = test_store();
        let result = handle_set(
            &store,
            "bad",
            "content",
            None,
            None,
            None,
            Some("not json"),
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            false,
        );
        assert!(result.is_err());
    }

    #[test]
    fn delete_removes_block() {
        let store = test_store();
        store
            .set_block(&MemoryBlock {
                label: "to_delete".to_string(),
                content: "bye".to_string(),
                ..MemoryBlock::default()
            })
            .unwrap();

        handle_delete(&store, "to_delete", false).unwrap();
        assert!(store.get_block("to_delete").unwrap().is_none());
    }

    #[test]
    fn list_empty_store() {
        let store = test_store();
        let result = handle_list(
            &store, "all", None, None, None, None, false, false, None, false,
        );
        assert!(result.is_ok());
    }

    #[test]
    fn search_finds_by_content() {
        let store = test_store();
        store
            .set_block(&MemoryBlock {
                label: "searchable".to_string(),
                content: "the quick brown fox".to_string(),
                ..MemoryBlock::default()
            })
            .unwrap();

        let blocks = store.list_blocks(&ListFilters::default()).unwrap();
        let matched: Vec<&MemoryBlock> = blocks
            .iter()
            .filter(|b| b.content.to_lowercase().contains("quick"))
            .collect();
        assert_eq!(matched.len(), 1);
    }

    #[test]
    fn replace_modifies_content() {
        let store = test_store();
        store
            .set_block(&MemoryBlock {
                label: "replaceable".to_string(),
                content: "hello world".to_string(),
                ..MemoryBlock::default()
            })
            .unwrap();

        handle_replace(&store, "replaceable", "world", "rust", false).unwrap();
        let block = store.get_block("replaceable").unwrap().unwrap();
        assert_eq!(block.content, "hello rust");
    }

    #[test]
    fn update_appends_content() {
        let store = test_store();
        store
            .set_block(&MemoryBlock {
                label: "updatable".to_string(),
                content: "original".to_string(),
                ..MemoryBlock::default()
            })
            .unwrap();

        handle_update(
            &store,
            "updatable",
            Some("appended"),
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            false,
        )
        .unwrap();
        let block = store.get_block("updatable").unwrap().unwrap();
        assert!(block.content.contains("original"));
        assert!(block.content.contains("appended"));
    }

    #[test]
    fn set_folds_a_duplicate_instead_of_creating_it() {
        let store = test_store();
        let set = |label: &str| {
            handle_set(
                &store,
                label,
                "the same note text",
                None,
                None,
                None,
                None,
                None,
                None,
                None,
                None,
                None,
                None,
                None,
                false,
            )
            .unwrap()
        };
        set("note_alpha_one");
        set("note_alpha_two");
        assert!(store.get_block("note_alpha_one").unwrap().is_some());
        assert!(store.get_block("note_alpha_two").unwrap().is_none());
    }
}
