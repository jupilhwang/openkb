//! Memory action handlers — advanced operations.
//!
//! Handles consolidate, stats, related, unarchive, recall,
//! handoff, distill, and promote actions.

use serde_json::json;

use crate::cli::common;
use crate::cli::formatter;
use std::path::PathBuf;

use crate::memory_blocks::improve::{improve, ImproveOptions};
use crate::memory_blocks::{MemoryBlock, MemoryBlockStore};
use crate::types::{CONSOLIDATION_DECAY_THRESHOLD, CONSOLIDATION_SIMILARITY_THRESHOLD};

use super::helpers::block_to_json;

pub fn handle_consolidate(store: &MemoryBlockStore, json_output: bool) -> anyhow::Result<()> {
    let result = store.consolidate(
        CONSOLIDATION_DECAY_THRESHOLD,
        CONSOLIDATION_SIMILARITY_THRESHOLD,
        true,
    )?;

    if json_output {
        formatter::print_json(&json!({
            "status": "ok",
            "result": {
                "total_evaluated": result.total_evaluated,
                "archived_count": result.archived_count,
                "dedup_archived_count": result.dedup_archived_count,
                "merge_count": result.merge_count,
                "purged_count": result.purged_count,
            }
        }));
    } else {
        let lines = [
            "Consolidation complete".to_string(),
            format!("Evaluated: {} blocks", result.total_evaluated),
            format!("Archived: {} blocks", result.archived_count),
            format!("Dedup archived: {} blocks", result.dedup_archived_count),
            format!("Merged: {} blocks", result.merge_count),
            format!("Purged: {} blocks", result.purged_count),
        ];
        formatter::print_text(&lines.join("\n"));
    }
    Ok(())
}

pub fn handle_stats(store: &MemoryBlockStore, json_output: bool) -> anyhow::Result<()> {
    let stats = store.get_stats()?;

    if json_output {
        formatter::print_json(&json!({
            "status": "ok",
            "result": {
                "total": stats.total,
                "active": stats.active,
                "archived": stats.archived,
                "avg_importance": stats.avg_importance,
                "avg_age_days": stats.avg_age_days,
                "capacity_entries_used": stats.capacity_entries_used,
                "capacity_entries_max": stats.capacity_entries_max,
                "capacity_bytes_used": stats.capacity_bytes_used,
                "capacity_bytes_max": stats.capacity_bytes_max,
            }
        }));
    } else {
        let lines = [
            format!("Total: {} blocks", stats.total),
            format!("Active: {} blocks", stats.active),
            format!("Archived: {} blocks", stats.archived),
            format!("Avg importance: {:.2}", stats.avg_importance),
            format!("Avg age: {:.1} days", stats.avg_age_days),
            format!(
                "Capacity entries: {}/{}",
                stats.capacity_entries_used, stats.capacity_entries_max
            ),
            format!(
                "Capacity bytes: {}/{}",
                stats.capacity_bytes_used, stats.capacity_bytes_max
            ),
        ];
        formatter::print_text(&lines.join("\n"));
    }
    Ok(())
}

pub fn handle_related(
    store: &MemoryBlockStore,
    label: &str,
    json_output: bool,
) -> anyhow::Result<()> {
    let related = store.get_related(label)?;

    if related.is_empty() {
        let msg = format!("No related blocks for '{label}'");
        if json_output {
            formatter::print_json(&json!({"status": "ok", "result": msg}));
        } else {
            formatter::print_text(&msg);
        }
        return Ok(());
    }

    if json_output {
        let items: Vec<serde_json::Value> = related
            .iter()
            .map(|r| {
                json!({
                    "label": r.label,
                    "relation": r.relation,
                    "direction": r.direction,
                })
            })
            .collect();
        formatter::print_json(&json!({"status": "ok", "result": items}));
    } else {
        let mut lines = vec![format!(
            "Related to '{}' ({} connections):",
            label,
            related.len()
        )];
        for r in &related {
            let arrow = if r.direction == "outgoing" {
                "→"
            } else {
                "←"
            };
            lines.push(format!("  {} {} ({})", arrow, r.label, r.relation));
        }
        formatter::print_text(&lines.join("\n"));
    }
    Ok(())
}

pub fn handle_traverse(
    store: &MemoryBlockStore,
    label: &str,
    depth: u32,
    relation: Option<&str>,
    json_output: bool,
) -> anyhow::Result<()> {
    let hits = store.traverse(label, depth, relation)?;
    if json_output {
        let items: Vec<serde_json::Value> = hits
            .iter()
            .map(|(label, depth)| json!({"label": label, "depth": depth}))
            .collect();
        formatter::print_json(&json!({"status": "ok", "result": items}));
    } else if hits.is_empty() {
        formatter::print_text(&format!("No linked blocks from '{label}'"));
    } else {
        let lines: Vec<String> = hits
            .iter()
            .map(|(label, depth)| format!("  d{depth} {label}"))
            .collect();
        formatter::print_text(&lines.join("\n"));
    }
    Ok(())
}

pub fn handle_unarchive(
    store: &MemoryBlockStore,
    label: &str,
    json_output: bool,
) -> anyhow::Result<()> {
    let block = store.unarchive_block(label)?;
    match block {
        Some(b) => {
            let msg = format!("Unarchived: memory block '{}'", b.label);
            if json_output {
                formatter::print_json(&json!({"status": "ok", "result": msg}));
            } else {
                formatter::print_text(&msg);
            }
        }
        None => {
            let existing = store.get_block(label)?;
            let msg = if existing.is_some() {
                format!("Block '{label}' is not archived")
            } else {
                format!("memory block not found: '{label}'")
            };
            anyhow::bail!("{msg}");
        }
    }
    Ok(())
}

pub fn handle_recall(
    store: &MemoryBlockStore,
    trigger: &str,
    project: Option<&str>,
    json_output: bool,
) -> anyhow::Result<()> {
    let valid_triggers = [
        "session_start",
        "before_task",
        "before_delegate",
        "on_failure",
    ];
    if !valid_triggers.contains(&trigger) {
        anyhow::bail!(
            "invalid trigger '{}'. Use: {}",
            trigger,
            valid_triggers.join(", ")
        );
    }

    let pack = store.recall(trigger, project)?;

    if json_output {
        let result: serde_json::Value = pack
            .iter()
            .map(|(section, blocks)| {
                let items: Vec<serde_json::Value> = blocks.iter().map(block_to_json).collect();
                (section.clone(), json!(items))
            })
            .collect::<serde_json::Map<String, serde_json::Value>>()
            .into();
        formatter::print_json(&json!({"status": "ok", "result": result}));
    } else {
        let mut lines = vec![format!("Recall Pack: trigger={trigger}")];
        let mut any_blocks = false;
        for (section, blocks) in &pack {
            if !blocks.is_empty() {
                any_blocks = true;
                lines.push(format!("\n## {} ({})", section, blocks.len()));
                for b in blocks.iter().take(5) {
                    lines.push(format!(
                        "- {} (imp={:.2}): {}",
                        b.label,
                        b.importance,
                        common::preview(&b.content, 100)
                    ));
                }
            }
        }
        if !any_blocks {
            lines.push("No memory blocks found for this trigger.".to_string());
        }
        formatter::print_text(&lines.join("\n"));
    }
    Ok(())
}

pub fn handle_handoff(
    store: &MemoryBlockStore,
    label: &str,
    content: &str,
    related_to_raw: Option<&str>,
    json_output: bool,
) -> anyhow::Result<()> {
    let related_to = common::parse_related_to(related_to_raw)?;

    let mut block = MemoryBlock {
        label: label.to_string(),
        content: content.to_string(),
        scope: "global".to_string(),
        tags: vec!["handoff".to_string()],
        importance: 0.6,
        memory_type: "handoff".to_string(),
        durability: "transient".to_string(),
        ..MemoryBlock::default()
    };
    if let Some(rels) = related_to {
        block.related_to = rels;
    }

    store.set_block(&block)?;
    let msg = format!("Handoff saved: '{}' ({} chars)", label, content.len());
    if json_output {
        formatter::print_json(&json!({"status": "ok", "result": msg}));
    } else {
        formatter::print_text(&msg);
    }
    Ok(())
}

pub fn handle_distill(
    store: &MemoryBlockStore,
    label: &str,
    content: &str,
    related_to_raw: Option<&str>,
    json_output: bool,
) -> anyhow::Result<()> {
    let related_to = common::parse_related_to(related_to_raw)?;

    let mut block = MemoryBlock {
        label: label.to_string(),
        content: content.to_string(),
        scope: "global".to_string(),
        tags: vec!["analysis".to_string()],
        importance: 0.7,
        memory_type: "analysis".to_string(),
        durability: "candidate".to_string(),
        ..MemoryBlock::default()
    };
    if let Some(rels) = related_to {
        block.related_to = rels;
    }

    store.set_block(&block)?;
    let msg = format!("Distilled: '{}' ({} chars)", label, content.len());
    if json_output {
        formatter::print_json(&json!({"status": "ok", "result": msg}));
    } else {
        formatter::print_text(&msg);
    }
    Ok(())
}

pub fn handle_promote(
    store: &MemoryBlockStore,
    label: &str,
    durability: &str,
    json_output: bool,
) -> anyhow::Result<()> {
    if !["candidate", "durable"].contains(&durability) {
        anyhow::bail!("invalid durability '{durability}'. Use: candidate, durable");
    }

    let mut block = store
        .get_block(label)?
        .ok_or_else(|| anyhow::anyhow!("memory block not found: '{label}'"))?;

    block.durability = durability.to_string();
    store.set_block(&block)?;

    let msg = format!("Promoted: '{}' → durability={}", label, durability);
    if json_output {
        formatter::print_json(&json!({"status": "ok", "result": msg}));
    } else {
        formatter::print_text(&msg);
    }
    Ok(())
}

pub fn handle_auto_promote(
    store: &MemoryBlockStore,
    dry_run: bool,
    json_output: bool,
) -> anyhow::Result<()> {
    let result = store.auto_promote(dry_run)?;

    if json_output {
        formatter::print_json(&json!({
            "status": "ok",
            "result": {
                "promoted_count": result.promoted_count,
                "total_candidates": result.total_candidates,
                "criteria_used": result.criteria_used,
                "dry_run": dry_run,
            }
        }));
    } else {
        let prefix = if dry_run { "[DRY RUN] " } else { "" };
        if result.promoted_count == 0 {
            let msg = format!(
                "{prefix}No promotions: {} candidate(s) evaluated, none qualified",
                result.total_candidates
            );
            formatter::print_text(&msg);
        } else {
            let mut lines = vec![format!(
                "{prefix}Promoted {} of {} candidate(s) to durable:",
                result.promoted_count, result.total_candidates
            )];
            if !result.criteria_used.is_empty() {
                lines.push(format!(
                    "Criteria used: {}",
                    result.criteria_used.join(", ")
                ));
            }
            formatter::print_text(&lines.join("\n"));
        }
    }
    Ok(())
}

pub fn handle_improve(
    store: &MemoryBlockStore,
    apply: bool,
    rules_file: Option<&str>,
    skills_dir: Option<&str>,
    min_errors: usize,
    min_skills: usize,
    json_output: bool,
) -> anyhow::Result<()> {
    let default_home = std::env::var_os("HOME").map(PathBuf::from);
    let rules_path = rules_file.map(PathBuf::from).or_else(|| {
        default_home
            .as_ref()
            .map(|h| h.join(".agents").join("AGENTS.md"))
    });
    let skills_path = skills_dir.map(PathBuf::from).or_else(|| {
        default_home
            .as_ref()
            .map(|h| h.join(".agents").join("skills"))
    });

    let report = improve(
        store,
        &ImproveOptions {
            apply,
            rules_file: rules_path,
            skills_dir: skills_path,
            min_errors,
            min_skills,
        },
    )?;

    if json_output {
        formatter::print_json(&json!({
            "status": "ok",
            "result": serde_json::to_value(&report)?,
        }));
    } else {
        let mut lines = vec![format!(
            "Self-improve ({}{}): {} rule candidate(s), {} skill candidate(s)",
            if apply { "applied" } else { "dry-run" },
            if report.rules_file_updated {
                ", rules file updated"
            } else {
                ""
            },
            report.rules.len(),
            report.skills.len()
        )];
        for rule in &report.rules {
            lines.push(format!(
                "  rule {} ({}x, written={})",
                rule.label, rule.count, rule.written
            ));
        }
        for skill in &report.skills {
            lines.push(format!(
                "  skill {} ({} ok, {} failed, created={})",
                skill.slug, skill.successes, skill.failures, skill.created
            ));
        }
        formatter::print_text(&lines.join("\n"));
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
    fn consolidate_runs_without_error() {
        let store = test_store();
        assert!(handle_consolidate(&store, false).is_ok());
    }

    #[test]
    fn stats_runs_without_error() {
        let store = test_store();
        assert!(handle_stats(&store, false).is_ok());
    }

    #[test]
    fn recall_validates_trigger() {
        let store = test_store();
        let result = handle_recall(&store, "invalid_trigger", None, false);
        assert!(result.is_err());
        assert!(result.unwrap_err().to_string().contains("invalid trigger"));
    }

    #[test]
    fn recall_session_start_works() {
        let store = test_store();
        assert!(handle_recall(&store, "session_start", None, false).is_ok());
    }

    #[test]
    fn handoff_creates_block() {
        let store = test_store();
        handle_handoff(&store, "Handoff_test", "handoff content", None, false).unwrap();

        let block = store.get_block("Handoff_test").unwrap().unwrap();
        assert_eq!(block.content, "handoff content");
        assert_eq!(block.memory_type, "handoff");
        assert_eq!(block.durability, "transient");
        assert!(block.tags.contains(&"handoff".to_string()));
    }

    #[test]
    fn distill_creates_block() {
        let store = test_store();
        handle_distill(&store, "Analysis_test", "analysis content", None, false).unwrap();

        let block = store.get_block("Analysis_test").unwrap().unwrap();
        assert_eq!(block.content, "analysis content");
        assert_eq!(block.memory_type, "analysis");
        assert_eq!(block.durability, "candidate");
    }

    #[test]
    fn promote_changes_durability() {
        let store = test_store();
        store
            .set_block(&MemoryBlock {
                label: "promotable".to_string(),
                content: "content".to_string(),
                durability: "transient".to_string(),
                ..MemoryBlock::default()
            })
            .unwrap();

        handle_promote(&store, "promotable", "durable", false).unwrap();
        let block = store.get_block("promotable").unwrap().unwrap();
        assert_eq!(block.durability, "durable");
    }

    #[test]
    fn promote_rejects_invalid_durability() {
        let store = test_store();
        store
            .set_block(&MemoryBlock {
                label: "promotable2".to_string(),
                content: "content".to_string(),
                ..MemoryBlock::default()
            })
            .unwrap();

        let result = handle_promote(&store, "promotable2", "invalid", false);
        assert!(result.is_err());
    }

    #[test]
    fn auto_promote_no_candidates() {
        let store = test_store();
        let result = handle_auto_promote(&store, false, false);
        assert!(result.is_ok());
    }

    #[test]
    fn auto_promote_qualifying_block() {
        let store = test_store();
        let mut block = MemoryBlock {
            label: "qualifying".to_string(),
            content: "content".to_string(),
            durability: "candidate".to_string(),
            importance: 0.85,
            frequency: 5,
            created_at: Some((chrono::Utc::now() - chrono::Duration::days(10)).to_rfc3339()),
            ..MemoryBlock::default()
        };
        store.set_block(&mut block).unwrap();

        let result = handle_auto_promote(&store, false, false);
        assert!(result.is_ok());

        let block = store.get_block("qualifying").unwrap().unwrap();
        assert_eq!(block.durability, "durable");
    }

    #[test]
    fn auto_promote_dry_run_does_not_promote() {
        let store = test_store();
        let mut block = MemoryBlock {
            label: "dry_run_test".to_string(),
            content: "content".to_string(),
            durability: "candidate".to_string(),
            importance: 0.85,
            frequency: 5,
            created_at: Some((chrono::Utc::now() - chrono::Duration::days(10)).to_rfc3339()),
            ..MemoryBlock::default()
        };
        store.set_block(&mut block).unwrap();

        let result = handle_auto_promote(&store, true, false);
        assert!(result.is_ok());

        let block = store.get_block("dry_run_test").unwrap().unwrap();
        assert_eq!(block.durability, "candidate");
    }
}
