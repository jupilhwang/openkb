//! Memory tool handlers.
//!
//! Implements the `memory` tool functionality.

use chrono::DateTime;

use crate::ctx_resume::{self, ResumeRequest};
use crate::memory_blocks::{BlockUpdates, ListFilters, MemoryBlock};
use crate::types::{CONSOLIDATION_DECAY_THRESHOLD, CONSOLIDATION_SIMILARITY_THRESHOLD};

use super::super::format::{format_memory_block, format_related_to, preview, status};
use super::super::params::MemoryParams;
use super::super::McpServer;
use super::search::MemorySearchParams;

impl McpServer {
    /// Handle the memory tool.
    pub async fn handle_memory(&self, params: MemoryParams) -> String {
        match params.action.as_str() {
            "get" => self.memory_get(params).await,
            "set" => self.memory_set(params).await,
            "delete" => self.memory_delete(params).await,
            "list" => self.memory_list(params).await,
            "search" => self.memory_search_action(params).await,
            "update" => self.memory_update(params).await,
            "replace" => self.memory_replace(params).await,
            "consolidate" => self.memory_consolidate(params).await,
            "stats" => self.memory_stats(params).await,
            "related" => self.memory_related(params).await,
            "unarchive" => self.memory_unarchive(params).await,
            "recall" => self.memory_recall(params).await,
            "handoff" => self.memory_handoff(params).await,
            "distill" => self.memory_distill(params).await,
            "promote" => self.memory_promote(params).await,
            "auto-promote" => self.memory_auto_promote(params).await,
            "log" => self.memory_log().await,
            other => status(
                "❌",
                "Error",
                &format!(
                    "invalid action: '{other}'. Use 'get', 'set', 'delete', 'list', \
                     'search', 'update', 'replace', 'consolidate', 'stats', 'related', \
                     'unarchive', 'recall', 'handoff', 'distill', 'promote', or 'auto-promote'"
                ),
            ),
        }
    }

    async fn memory_get(&self, params: MemoryParams) -> String {
        let label = match &params.label {
            Some(l) if !l.is_empty() => l,
            _ => return status("❌", "Error", "label is required for 'get' action"),
        };
        let store = self.state.memory_store.lock().await;
        match store.get_block(label) {
            Ok(Some(block)) => {
                let _ = store.increment_frequency(label);
                let ro_flag = if block.read_only { " [read-only]" } else { "" };
                let mut lines =
                    vec![format!("### {} [{}]{}", block.label, block.scope, ro_flag)];
                if block.archived {
                    lines.push(format!(
                        "⚠️ **This block is archived.** \
                         Use `memory(action='unarchive', label='{}')` to restore it.",
                        block.label
                    ));
                }
                if !block.description.is_empty() {
                    lines.push(format!("**Description**: {}", block.description));
                }
                if !block.tags.is_empty() {
                    lines.push(format!("**Tags**: {}", block.tags.join(", ")));
                }
                if let Some(ref p) = block.prediction {
                    lines.push(format!("**Prediction**: {p}"));
                }
                if let Some(ref v) = block.verify_by {
                    lines.push(format!("**Verify by**: {v}"));
                }
                if let Some(ref o) = block.outcome {
                    lines.push(format!("**Outcome**: {o}"));
                }
                if !block.related_to.is_empty() {
                    lines.push(format!(
                        "**Related**: {}",
                        format_related_to(&block.related_to)
                    ));
                }
                lines.push(format!(
                    "**Size**: {}/{} chars",
                    block.content.len(),
                    block.limit
                ));
                lines.push(String::new());
                lines.push(if block.content.is_empty() {
                    "(empty)".to_string()
                } else {
                    block.content.clone()
                });
                lines.join("\n")
            }
            Ok(None) => status(
                "❌",
                "Error",
                &format!("memory block not found: '{label}'"),
            ),
            Err(e) => status("❌", "Error", &e.to_string()),
        }
    }

    async fn memory_set(&self, params: MemoryParams) -> String {
        let label = match &params.label {
            Some(l) if !l.is_empty() => l.clone(),
            _ => return status("❌", "Error", "label is required for 'set' action"),
        };
        let content = match &params.content {
            Some(c) if !c.is_empty() => c.clone(),
            _ => return status("❌", "Error", "content is required for 'set' action"),
        };

        let scope = match params.scope.as_deref() {
            Some("all") | None => "global",
            Some(s) => s,
        };

        let mut block = MemoryBlock {
            label: label.clone(),
            content,
            scope: scope.to_string(),
            project: params.project.clone(),
            description: params.description.clone().unwrap_or_default(),
            tags: params.tags.clone().unwrap_or_default(),
            importance: params.importance.unwrap_or(0.5),
            related_to: params.related_to.clone().unwrap_or_default(),
            memory_type: params.memory_type.clone().unwrap_or_default(),
            durability: params.durability.clone().unwrap_or_default(),
            prediction: params.prediction.clone(),
            verify_by: params.verify_by.clone(),
            outcome: params.outcome.clone(),
            ..Default::default()
        };

        if let Some(limit) = params.limit {
            block.limit = limit as i32;
        }

        let store = self.state.memory_store.lock().await;
        match store.set_block(&block) {
            Ok(()) => {
                let saved = store.get_block(&label).ok().flatten();
                let proj_info = match &params.project {
                    Some(p) if !p.is_empty() => format!(", project={p}"),
                    _ => String::new(),
                };
                let content_len = saved.as_ref().map(|b| b.content.len()).unwrap_or(0);
                let limit_val = saved.as_ref().map(|b| b.limit).unwrap_or(block.limit);
                status(
                    "✅",
                    "Saved",
                    &format!(
                        "memory block '{label}' ({content_len}/{limit_val} chars, scope={scope}{proj_info})"
                    ),
                )
            }
            Err(e) => status("❌", "Error", &e.to_string()),
        }
    }

    async fn memory_delete(&self, params: MemoryParams) -> String {
        let label = match &params.label {
            Some(l) if !l.is_empty() => l,
            _ => return status("❌", "Error", "label is required for 'delete' action"),
        };
        let store = self.state.memory_store.lock().await;
        match store.delete_block(label) {
            Ok(()) => status("✅", "Deleted", &format!("memory block '{label}'")),
            Err(e) => status("❌", "Error", &e.to_string()),
        }
    }

    async fn memory_list(&self, params: MemoryParams) -> String {
        let store = self.state.memory_store.lock().await;
        let scope = params.scope.as_deref().unwrap_or("all");
        let include_archived = params.include_archived.unwrap_or(false);
        let include_event_logs = params.include_event_logs.unwrap_or(false);

        let filters = ListFilters {
            scope: Some(scope.to_string()),
            project: params.project.clone(),
            include_global: params.project.is_some(),
            tags: params.tags.clone(),
            include_archived,
            memory_type: params.memory_type.clone(),
            include_event_logs,
            ..Default::default()
        };

        match store.list_blocks(&filters) {
            Ok(blocks) => {
                if blocks.is_empty() {
                    let mut filter_info = format!("scope={scope}");
                    if let Some(ref p) = params.project {
                        filter_info.push_str(&format!(", project={p}"));
                    }
                    if let Some(ref t) = params.tags {
                        filter_info.push_str(&format!(", tags={t:?}"));
                    }
                    return status("ℹ️", "No memory blocks found", &filter_info);
                }
                blocks
                    .iter()
                    .map(format_memory_block)
                    .collect::<Vec<_>>()
                    .join("\n\n")
            }
            Err(e) => status("❌", "Error", &e.to_string()),
        }
    }

    async fn memory_search_action(&self, params: MemoryParams) -> String {
        let query = match &params.query {
            Some(q) if !q.is_empty() => q.as_str(),
            _ => return status("❌", "Error", "query is required for 'search' action"),
        };
        let limit = params.limit.unwrap_or(5).clamp(1, 100) as usize;
        let decay_aware = params.decay_aware.unwrap_or(false);

        self.search_memory(
            query,
            limit,
            crate::memory_search::SearchMode::Hybrid,
            MemorySearchParams {
                tags: params.tags.as_deref(),
                min_importance: params.min_importance,
                max_age_days: None,
                decay_aware,
                project: params.project.as_deref(),
            },
        )
        .await
    }

    async fn memory_update(&self, params: MemoryParams) -> String {
        let label = match &params.label {
            Some(l) if !l.is_empty() => l.clone(),
            _ => return status("❌", "Error", "label is required for 'update' action"),
        };
        let store = self.state.memory_store.lock().await;

        // If content provided, append to existing
        if let Some(ref new_content) = params.content {
            let existing = match store.get_block(&label) {
                Ok(Some(b)) => b,
                Ok(None) => {
                    return status(
                        "❌",
                        "Error",
                        &format!("memory block not found: '{label}'"),
                    )
                }
                Err(e) => return status("❌", "Error", &e.to_string()),
            };

            let combined = format!("{}{}", existing.content, new_content);
            let scope = match params.scope.as_deref() {
                Some(s) if s != "all" => s.to_string(),
                _ => existing.scope.clone(),
            };

            let mut block = existing.clone();
            block.content = combined;
            block.scope = scope;
            if let Some(ref desc) = params.description {
                block.description = desc.clone();
            }
            if let Some(limit) = params.limit {
                block.limit = limit as i32;
            }
            if let Some(ref tags) = params.tags {
                block.tags = tags.clone();
            }
            if let Some(ref v) = params.prediction {
                block.prediction = Some(v.clone());
            }
            if let Some(ref v) = params.verify_by {
                block.verify_by = Some(v.clone());
            }
            if let Some(ref v) = params.outcome {
                block.outcome = Some(v.clone());
            }

            match store.set_block(&block) {
                Ok(()) => {
                    let proj_info = block
                        .project
                        .as_ref()
                        .map(|p| format!(", project={p}"))
                        .unwrap_or_default();
                    status(
                        "✅",
                        "Updated",
                        &format!(
                            "memory block '{}' (scope={}{}, {}/{} chars)",
                            block.label,
                            block.scope,
                            proj_info,
                            block.content.len(),
                            block.limit
                        ),
                    )
                }
                Err(e) => status("❌", "Error", &e.to_string()),
            }
        } else {
            // Metadata-only update
            let updates = BlockUpdates {
                scope: params
                    .scope
                    .as_deref()
                    .filter(|s| *s != "all")
                    .map(|s| s.to_string()),
                project: if params.clear_project.unwrap_or(false) {
                    Some(None)
                } else {
                    params.project.map(Some)
                },
                description: params.description.clone(),
                limit: params.limit.map(|l| l as i32),
                tags: params.tags.clone(),
                prediction: params.prediction.clone(),
                verify_by: params.verify_by.clone(),
                outcome: params.outcome.clone(),
            };

            match store.update_block(&label, &updates) {
                Ok(()) => {
                    let block = store.get_block(&label).ok().flatten();
                    let scope = block
                        .as_ref()
                        .map(|b| b.scope.as_str())
                        .unwrap_or("global");
                    let proj_info = block
                        .as_ref()
                        .and_then(|b| b.project.as_ref())
                        .map(|p| format!(", project={p}"))
                        .unwrap_or_default();
                    let content_len = block.as_ref().map(|b| b.content.len()).unwrap_or(0);
                    let limit_val = block.as_ref().map(|b| b.limit).unwrap_or(5000);
                    status(
                        "✅",
                        "Updated",
                        &format!(
                            "memory block '{label}' (scope={scope}{proj_info}, {content_len}/{limit_val} chars)"
                        ),
                    )
                }
                Err(e) => status("❌", "Error", &e.to_string()),
            }
        }
    }

    async fn memory_replace(&self, params: MemoryParams) -> String {
        let label = match &params.label {
            Some(l) if !l.is_empty() => l,
            _ => return status("❌", "Error", "label is required for 'replace' action"),
        };
        let old_str = match &params.old_str {
            Some(s) if !s.is_empty() => s.as_str(),
            _ => return status("❌", "Error", "old_str is required for 'replace' action"),
        };
        let new_str = match &params.new_str {
            Some(s) if !s.is_empty() => s.as_str(),
            _ => return status("❌", "Error", "new_str is required for 'replace' action"),
        };

        let store = self.state.memory_store.lock().await;
        match store.replace_content(label, old_str, new_str) {
            Ok(()) => {
                let block = store.get_block(label).ok().flatten();
                let content_len = block.as_ref().map(|b| b.content.len()).unwrap_or(0);
                let limit_val = block.as_ref().map(|b| b.limit).unwrap_or(5000);
                status(
                    "✅",
                    "Updated",
                    &format!("memory block '{label}' ({content_len}/{limit_val} chars)"),
                )
            }
            Err(e) => status("❌", "Error", &e.to_string()),
        }
    }

    async fn memory_consolidate(&self, _params: MemoryParams) -> String {
        let store = self.state.memory_store.lock().await;
        match store.consolidate(
            CONSOLIDATION_DECAY_THRESHOLD,
            CONSOLIDATION_SIMILARITY_THRESHOLD,
            true,
        ) {
            Ok(result) => {
                let lines = [status("✅", "Consolidation complete", ""),
                    format!("**Evaluated**: {} blocks", result.total_evaluated),
                    format!("**Archived**: {} blocks", result.archived_count),
                    format!("**Dedup archived**: {} blocks", result.dedup_archived_count),
                    format!("**Merged**: {} blocks", result.merge_count),
                    format!("**Purged**: {} blocks", result.purged_count),
                    format!("**Decay threshold**: {}", result.decay_threshold)];
                lines.join("\n")
            }
            Err(e) => status("❌", "Error", &e.to_string()),
        }
    }

    async fn memory_stats(&self, _params: MemoryParams) -> String {
        let store = self.state.memory_store.lock().await;
        match store.get_stats() {
            Ok(stats) => {
                let mut lines = vec![
                    status("📊", "Memory Stats", ""),
                    format!("**Total**: {} blocks", stats.total),
                    format!("**Active**: {} blocks", stats.active),
                    format!("**Archived**: {} blocks", stats.archived),
                    format!("**Avg importance**: {:.2}", stats.avg_importance),
                    format!("**Avg age**: {:.1} days", stats.avg_age_days),
                    format!(
                        "**Capacity entries**: {}/{}",
                        stats.capacity_entries_used, stats.capacity_entries_max
                    ),
                    format!(
                        "**Capacity bytes**: {}/{}",
                        stats.capacity_bytes_used, stats.capacity_bytes_max
                    ),
                ];
                if !stats.top_patterns.is_empty() {
                    lines.push("**Top patterns**:".to_string());
                    for (label, freq) in &stats.top_patterns {
                        lines.push(format!("  - {label} (freq={freq})"));
                    }
                }
                lines.join("\n")
            }
            Err(e) => status("❌", "Error", &e.to_string()),
        }
    }

    async fn memory_related(&self, params: MemoryParams) -> String {
        let label = match &params.label {
            Some(l) if !l.is_empty() => l,
            _ => return status("❌", "Error", "label is required for 'related' action"),
        };
        let store = self.state.memory_store.lock().await;
        match store.get_related(label) {
            Ok(related) => {
                if related.is_empty() {
                    return status(
                        "ℹ️",
                        "No related blocks",
                        &format!("'{label}' has no relationships"),
                    );
                }
                let mut lines =
                    vec![format!("### Related to '{label}' ({} connections)", related.len())];
                for r in &related {
                    let direction = if r.direction == "outgoing" {
                        "→"
                    } else {
                        "←"
                    };
                    lines.push(format!("- {direction} **{}** ({})", r.label, r.relation));
                }
                lines.join("\n")
            }
            Err(e) => status("❌", "Error", &e.to_string()),
        }
    }

    async fn memory_unarchive(&self, params: MemoryParams) -> String {
        let label = match &params.label {
            Some(l) if !l.is_empty() => l,
            _ => return status("❌", "Error", "label is required for 'unarchive' action"),
        };
        let store = self.state.memory_store.lock().await;
        match store.unarchive_block(label) {
            Ok(Some(_block)) => status(
                "✅",
                "Unarchived",
                &format!("memory block '{label}' restored (last_accessed reset)"),
            ),
            Ok(None) => {
                // Determine why: not found or not archived
                match store.get_block(label) {
                    Ok(Some(_)) => status(
                        "ℹ️",
                        "Already active",
                        &format!("memory block '{label}' is not archived"),
                    ),
                    _ => status(
                        "❌",
                        "Error",
                        &format!("memory block not found: '{label}'"),
                    ),
                }
            }
            Err(e) => status("❌", "Error", &e.to_string()),
        }
    }

    async fn memory_recall(&self, params: MemoryParams) -> String {
        let valid_triggers = ["session_start", "before_task", "before_delegate", "on_failure"];

        // Resolve trigger
        let effective_trigger = if let Some(ref t) = params.trigger {
            t.as_str()
        } else if let Some(ref q) = params.query {
            if valid_triggers.contains(&q.as_str()) {
                q.as_str()
            } else {
                return status(
                    "❌",
                    "Error",
                    &format!(
                        "invalid recall query: '{}' is not a valid trigger. \
                         Use trigger= with one of: {}",
                        q,
                        valid_triggers.join(", ")
                    ),
                );
            }
        } else {
            return status(
                "❌",
                "Error",
                &format!(
                    "trigger is required for 'recall' action. Valid triggers: {}",
                    valid_triggers.join(", ")
                ),
            );
        };

        if !valid_triggers.contains(&effective_trigger) {
            return status(
                "❌",
                "Error",
                &format!(
                    "invalid trigger: '{effective_trigger}'. Use: {}",
                    valid_triggers.join(", ")
                ),
            );
        }

        let store = self.state.memory_store.lock().await;
        let recall_result = match store.recall(effective_trigger, params.project.as_deref()) {
            Ok(pack) => {
                let mut lines = vec![status(
                    "📦",
                    "Recall Pack",
                    &format!("trigger={effective_trigger}"),
                )];
                let mut has_blocks = false;
                for (section, blocks) in &pack {
                    if !blocks.is_empty() {
                        has_blocks = true;
                        lines.push(format!("\n## {section} ({})", blocks.len()));
                        for b in blocks.iter().take(5) {
                            lines.push(format!(
                                "- **{}** (imp={:.2}): {}",
                                b.label,
                                b.importance,
                                preview(&b.content, 100)
                            ));
                        }
                    }
                }
                if !has_blocks {
                    lines.push("No memory blocks found for this trigger.".to_string());
                }
                lines.join("\n")
            }
            Err(e) => return status("❌", "Error", &e.to_string()),
        };

        // If k or since params are provided, also include event store data (ctx_resume logic)
        if params.k.is_some() || params.since.is_some() {
            let event_store = match &self.state.event_store {
                Some(store) => store,
                None => return recall_result, // No event store, just return memory recall
            };

            let k = params.k.unwrap_or(10).clamp(1, 100);

            let since = params.since.and_then(|s| {
                match DateTime::parse_from_rfc3339(&s) {
                    Ok(dt) => Some(dt.with_timezone(&chrono::Utc)),
                    Err(_) => {
                        eprintln!("[openkb] Invalid 'since' datetime (ignored): {s}");
                        None
                    }
                }
            });

            let req = ResumeRequest {
                k: k as usize,
                since,
                tags: params.tags.unwrap_or_default(),
                query: params.query,
            };

            let origin = self.make_origin("recall_resume");
            let event_guard = event_store.lock().await;

            match ctx_resume::ctx_resume(req, &*store, &*event_guard, origin) {
                Ok(envelope) => {
                    let data = envelope
                        .payload
                        .data
                        .as_ref()
                        .map(|v| serde_json::to_string_pretty(v).unwrap_or_default())
                        .unwrap_or_else(|| "[no event data]".to_string());
                    format!("{recall_result}\n\n## Event Context\n\n{data}")
                }
                Err(e) => {
                    format!("{recall_result}\n\n⚠️ Event context unavailable: {e}")
                }
            }
        } else {
            recall_result
        }
    }

    async fn memory_handoff(&self, params: MemoryParams) -> String {
        let label = match &params.label {
            Some(l) if !l.is_empty() => l.clone(),
            _ => return status("❌", "Error", "label is required for 'handoff' action"),
        };
        let content = match &params.content {
            Some(c) if !c.is_empty() => c.clone(),
            _ => return status("❌", "Error", "content is required for 'handoff' action"),
        };

        let block = MemoryBlock {
            label: label.clone(),
            content,
            scope: "global".to_string(),
            project: params.project.clone(),
            tags: params.tags.clone().unwrap_or_else(|| vec!["handoff".to_string()]),
            importance: params.importance.unwrap_or(0.6),
            related_to: params.related_to.clone().unwrap_or_default(),
            memory_type: "handoff".to_string(),
            durability: "transient".to_string(),
            ..Default::default()
        };

        let store = self.state.memory_store.lock().await;
        match store.set_block(&block) {
            Ok(()) => status(
                "✅",
                "Handoff saved",
                &format!(
                    "'{}' (type=handoff, {} chars)",
                    label,
                    block.content.len()
                ),
            ),
            Err(e) => status("❌", "Error", &e.to_string()),
        }
    }

    async fn memory_distill(&self, params: MemoryParams) -> String {
        let label = match &params.label {
            Some(l) if !l.is_empty() => l.clone(),
            _ => return status("❌", "Error", "label is required for 'distill' action"),
        };
        let content = match &params.content {
            Some(c) if !c.is_empty() => c.clone(),
            _ => return status("❌", "Error", "content is required for 'distill' action"),
        };

        let block = MemoryBlock {
            label: label.clone(),
            content: content.clone(),
            scope: "global".to_string(),
            project: params.project.clone(),
            tags: params
                .tags
                .clone()
                .unwrap_or_else(|| vec!["analysis".to_string()]),
            importance: params.importance.unwrap_or(0.7),
            related_to: params.related_to.clone().unwrap_or_default(),
            memory_type: "analysis".to_string(),
            durability: "candidate".to_string(),
            ..Default::default()
        };

        let store = self.state.memory_store.lock().await;
        match store.set_block(&block) {
            Ok(()) => {
                let saved = store.get_block(&label).ok().flatten();
                let dur = saved
                    .as_ref()
                    .map(|b| b.durability.as_str())
                    .unwrap_or("candidate");
                status(
                    "✅",
                    "Distilled",
                    &format!(
                        "'{}' (type=analysis, durability={}, {} chars)",
                        label,
                        dur,
                        content.len()
                    ),
                )
            }
            Err(e) => status("❌", "Error", &e.to_string()),
        }
    }

    async fn memory_promote(&self, params: MemoryParams) -> String {
        let label = match &params.label {
            Some(l) if !l.is_empty() => l.clone(),
            _ => return status("❌", "Error", "label is required for 'promote' action"),
        };

        // content param repurposed as durability value
        let durability = params.content.as_deref().unwrap_or("durable");
        let valid = ["transient", "candidate", "durable"];
        if !valid.contains(&durability) {
            return status(
                "❌",
                "Error",
                &format!(
                    "invalid durability: '{durability}'. Use: {}",
                    valid.join(", ")
                ),
            );
        }

        let store = self.state.memory_store.lock().await;
        // Get existing block, update durability
        match store.get_block(&label) {
            Ok(Some(mut block)) => {
                block.durability = durability.to_string();
                match store.set_block(&block) {
                    Ok(()) => status(
                        "✅",
                        "Promoted",
                        &format!("'{label}' → durability={durability}"),
                    ),
                    Err(e) => status("❌", "Error", &e.to_string()),
                }
            }
            Ok(None) => status(
                "❌",
                "Error",
                &format!("memory block not found: '{label}'"),
            ),
            Err(e) => status("❌", "Error", &e.to_string()),
        }
    }

    async fn memory_auto_promote(&self, params: MemoryParams) -> String {
        let dry_run = params.dry_run.unwrap_or(false);
        let store = self.state.memory_store.lock().await;
        match store.auto_promote(dry_run) {
            Ok(result) => {
                let prefix = if dry_run { "[DRY RUN] " } else { "" };
                if result.promoted_count == 0 {
                    status(
                        "ℹ️",
                        &format!("{prefix}No promotions"),
                        &format!(
                            "No candidate blocks qualified for promotion (evaluated {})",
                            result.total_candidates
                        ),
                    )
                } else {
                    let mut lines = vec![format!(
                        "{}Promoted {} of {} candidate block(s) to durable:",
                        prefix, result.promoted_count, result.total_candidates
                    )];
                    if !result.criteria_used.is_empty() {
                        lines.push(format!(
                            "Criteria used: {}",
                            result.criteria_used.join(", ")
                        ));
                    }
                    lines.join("\n")
                }
            }
            Err(e) => status("❌", "Error", &e.to_string()),
        }
    }

    async fn memory_log(&self) -> String {
        status(
            "❌",
            "Removed",
            "memory(action='log') has been removed because mutable memory blocks \
             are not audit-safe. Use memory(action='set') with appropriate tags \
             instead (e.g. tags=['event-log', 'pdca']).",
        )
    }
}
