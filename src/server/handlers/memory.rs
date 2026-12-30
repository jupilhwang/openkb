//! Memory tool handlers.
//!
//! Implements the `memory` tool functionality.

use std::collections::HashMap;

use chrono::DateTime;

use crate::ctx_resume::{self, ResumeRequest};
use crate::memory_blocks::trace::{ReasoningTrace, TRACE_TYPE};
use crate::memory_blocks::{
    lexical_scores, BlockUpdates, ListFilters, MemoryBlock, WriteOutcome, REL_SUPERSEDED_BY,
};
use crate::types::{CONSOLIDATION_DECAY_THRESHOLD, CONSOLIDATION_SIMILARITY_THRESHOLD};

use super::super::format::{format_memory_block, format_related_to, preview, status};
use super::super::params::MemoryParams;
use super::super::McpServer;
use super::search::{apply_decay_scoring, MemorySearchParams};

fn memory_limit(value: i64) -> Result<i32, String> {
    if value <= 0 {
        return Err("limit must be a positive number of characters".to_string());
    }
    i32::try_from(value).map_err(|_| "limit exceeds the supported character range".to_string())
}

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
            "supersede" => self.memory_supersede(params).await,
            "review" => self.memory_review().await,
            "dismiss" => self.memory_dismiss(params).await,
            other => status(
                "❌",
                "Error",
                &format!(
                    "invalid action: '{other}'. Use 'get', 'set', 'delete', 'list', \
                     'search', 'update', 'replace', 'consolidate', 'stats', 'related', \
                     'unarchive', 'recall', 'handoff', 'distill', 'promote', 'auto-promote', \
                     'supersede', 'review', or 'dismiss'"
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
                let mut lines = vec![format!("### {} [{}]{}", block.label, block.scope, ro_flag)];
                if block.archived {
                    lines.push(format!(
                        "⚠️ **This block is archived.** \
                         Use `memory(action='unarchive', label='{}')` to restore it.",
                        block.label
                    ));
                }
                let replaced_by: Vec<String> = store
                    .get_related(label)
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|r| r.direction == "outgoing" && r.relation == REL_SUPERSEDED_BY)
                    .map(|r| r.label)
                    .collect();
                if !replaced_by.is_empty() {
                    lines.push(format!("↪ **Superseded by**: {}", replaced_by.join(", ")));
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
                    block.content.chars().count(),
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
            Ok(None) => status("❌", "Error", &format!("memory block not found: '{label}'")),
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
            block.limit = match memory_limit(limit) {
                Ok(v) => v,
                Err(e) => return status("❌", "Error", &e),
            };
        }

        // Resolution + dedup happen here, on write, so duplicates are never created.
        let outcome = self.write_block(&block).await;
        let store = self.state.memory_store.lock().await;
        match outcome {
            Ok(WriteOutcome::Merged { into, score }) => status(
                "🔀",
                "Merged",
                &format!(
                    "'{label}' was a duplicate of '{into}' (similarity {score:.2}); \
                     its new lines were folded into '{into}' and no new block was created"
                ),
            ),
            Ok(outcome) => {
                let saved = store.get_block(&label).ok().flatten();
                let proj_info = match &params.project {
                    Some(p) if !p.is_empty() => format!(", project={p}"),
                    _ => String::new(),
                };
                let content_len = saved
                    .as_ref()
                    .map(|b| b.content.chars().count())
                    .unwrap_or(0);
                let limit_val = saved.as_ref().map(|b| b.limit).unwrap_or(block.limit);
                let mut msg = status(
                    "✅",
                    "Saved",
                    &format!(
                        "memory block '{label}' ({content_len}/{limit_val} chars, scope={scope}{proj_info})"
                    ),
                );
                if let WriteOutcome::Review { with, score } = outcome {
                    msg.push_str(&format!(
                        "\n⚠️ possible duplicate of '{with}' (similarity {score:.2}); \
                         queued for review (memory action 'review')"
                    ));
                }
                msg
            }
            Err(e) => status("❌", "Error", &e.to_string()),
        }
    }

    /// Every write path goes through here: resolve and dedup against existing
    /// blocks, then store.
    ///
    /// Writes with nothing to compare against finish under one store lock and
    /// never queue. The rest run one at a time under `dedup_lock`, re-reading
    /// candidates after the wait. The store lock is not held while embedding.
    pub(crate) async fn write_block(
        &self,
        block: &MemoryBlock,
    ) -> crate::error::Result<WriteOutcome> {
        let th = self.state.dedup.thresholds;
        let fast_outcome = {
            let store = self.state.memory_store.lock().await;
            if store.dedup_candidates(block)?.is_empty() {
                Some(store.write_deduped_fresh(block, &HashMap::new(), th)?)
            } else {
                None
            }
        };
        if let Some(outcome) = fast_outcome {
            self.cache_written_block_embedding(block, &outcome).await;
            return Ok(outcome);
        }
        let _serialized = self.state.dedup_lock.lock().await;
        let candidates = {
            let store = self.state.memory_store.lock().await;
            store.dedup_candidates(block)?
        };
        let (scores, block_vec) = if candidates.is_empty() {
            (HashMap::new(), None)
        } else {
            self.dedup_scores(block, candidates).await
        };
        let outcome = {
            let store = self.state.memory_store.lock().await;
            let outcome = store.write_deduped_fresh(block, &scores, th)?;
            // Keep the new block's vector, so the next write does not re-embed it.
            // Cache the stored content: long blocks are truncated to their limit.
            if let (Some(v), true) = (
                block_vec,
                matches!(outcome, WriteOutcome::Created | WriteOutcome::Review { .. }),
            ) {
                if let Ok(Some(saved)) = store.get_block(&block.label) {
                    let _ = store.cache_embeddings(
                        &self.state.config.embedding_model,
                        &[(saved.label.clone(), saved.content.clone(), v)],
                    );
                }
            }
            outcome
        };
        self.cache_written_block_embedding(block, &outcome).await;
        Ok(outcome)
    }

    /// Ensure the written block (or merge survivor) has a cached vector so
    /// memory semantic search can use every active block.
    async fn cache_written_block_embedding(&self, block: &MemoryBlock, outcome: &WriteOutcome) {
        let label = match outcome {
            WriteOutcome::Created | WriteOutcome::Review { .. } | WriteOutcome::Updated => {
                block.label.as_str()
            }
            WriteOutcome::Merged { into, .. } => into.as_str(),
        };
        let cfg = &self.state.config;
        let Some(saved) = ({
            let store = self.state.memory_store.lock().await;
            store.get_block(label).ok().flatten()
        }) else {
            return;
        };
        {
            let store = self.state.memory_store.lock().await;
            if store
                .cached_embeddings(&cfg.embedding_model, std::slice::from_ref(&saved))
                .contains_key(&saved.label)
            {
                return;
            }
        }
        let backing_off = self
            .state
            .embed_backoff_until
            .lock()
            .ok()
            .map(|t| t.is_some_and(|until| until > std::time::Instant::now()))
            .unwrap_or(false);
        if backing_off {
            return;
        }
        use crate::semantic::EmbeddingClient;
        let client = crate::semantic::OllamaEmbeddingClient::new(
            &cfg.embedding_base_url,
            &cfg.embedding_model,
        )
        .with_api_key(crate::config::resolve_api_key(&cfg.embedding_base_url));
        let embedded = tokio::time::timeout(
            std::time::Duration::from_secs(self.state.dedup.embed_timeout_secs.max(1)),
            client.embed(vec![saved.content.clone()]),
        )
        .await;
        match embedded {
            Ok(Ok(mut embs)) if !embs.is_empty() && !embs[0].is_empty() => {
                let v = embs.remove(0);
                let store = self.state.memory_store.lock().await;
                let _ = store.cache_embeddings(
                    &cfg.embedding_model,
                    &[(saved.label.clone(), saved.content.clone(), v)],
                );
            }
            _ => {
                if let Ok(mut until) = self.state.embed_backoff_until.lock() {
                    *until = Some(
                        std::time::Instant::now()
                            + std::time::Duration::from_secs(self.state.dedup.embed_backoff_secs),
                    );
                }
            }
        }
    }

    /// Character similarity off the async workers: it is O(n·m) per candidate.
    async fn lexical_off_thread(
        block: &MemoryBlock,
        candidates: Vec<MemoryBlock>,
        floor: f64,
    ) -> HashMap<String, f64> {
        let block = block.clone();
        tokio::task::spawn_blocking(move || lexical_scores(&block, &candidates, floor))
            .await
            .unwrap_or_default()
    }

    /// Similarity of `block` to each candidate, and the new block's own vector
    /// when it could be embedded.
    ///
    /// Candidate embeddings come from the persistent cache; only misses are
    /// embedded, within the `embed_timeout_secs` budget (fresh ones are cached as
    /// they arrive). A failure or timeout switches the embedding server off for
    /// `embed_backoff_secs`.
    ///
    /// One scale per write: cosine only when the new block and every candidate
    /// have vectors. Otherwise every candidate is scored by characters, so a write
    /// never compares a cosine score with a character score.
    async fn dedup_scores(
        &self,
        block: &MemoryBlock,
        candidates: Vec<MemoryBlock>,
    ) -> (HashMap<String, f64>, Option<Vec<f32>>) {
        let cfg = &self.state.config;
        let dedup = self.state.dedup;
        let floor = dedup.thresholds.review;

        let backing_off = self
            .state
            .embed_backoff_until
            .lock()
            .map(|t| t.is_some_and(|until| until > std::time::Instant::now()))
            .unwrap_or(false);
        if backing_off {
            return (
                Self::lexical_off_thread(block, candidates, floor).await,
                None,
            );
        }

        let deadline =
            tokio::time::Instant::now() + std::time::Duration::from_secs(dedup.embed_timeout_secs);
        let mut vectors = {
            let store = self.state.memory_store.lock().await;
            store.cached_embeddings(&cfg.embedding_model, &candidates)
        };

        // The new block goes first so one early failure sends everything lexical.
        let mut queue: Vec<(Option<&MemoryBlock>, &str)> = vec![(None, block.content.as_str())];
        queue.extend(
            candidates
                .iter()
                .filter(|c| !vectors.contains_key(&c.label))
                .map(|c| (Some(c), c.content.as_str())),
        );

        let client = crate::semantic::OllamaEmbeddingClient::new(
            &cfg.embedding_base_url,
            &cfg.embedding_model,
        )
        .with_api_key(crate::config::resolve_api_key(&cfg.embedding_base_url));
        let semantic = crate::semantic::SemanticSearch::new(
            client,
            crate::vector_store::VectorStore::new(&cfg.embedding_model),
        );

        let mut block_vec: Option<Vec<f32>> = None;
        let mut fresh: Vec<(String, String, Vec<f32>)> = Vec::new();
        let mut failed = false;
        for chunk in queue.chunks(crate::types::SEMANTIC_BATCH_SIZE) {
            let texts = chunk.iter().map(|(_, t)| t.to_string()).collect();
            let embedded = tokio::time::timeout_at(deadline, semantic.embed_batch(texts)).await;
            let embs = match embedded {
                Ok(Ok(embs)) if embs.len() == chunk.len() => embs,
                _ => {
                    failed = true;
                    break;
                }
            };
            for ((owner, _), v) in chunk.iter().zip(embs) {
                if v.is_empty() {
                    continue;
                }
                match owner {
                    None => block_vec = Some(v),
                    Some(c) => {
                        fresh.push((c.label.clone(), c.content.clone(), v.clone()));
                        vectors.insert(c.label.clone(), v);
                    }
                }
            }
        }
        if failed {
            if let Ok(mut until) = self.state.embed_backoff_until.lock() {
                *until = Some(
                    std::time::Instant::now()
                        + std::time::Duration::from_secs(dedup.embed_backoff_secs),
                );
            }
        }
        if !fresh.is_empty() {
            let store = self.state.memory_store.lock().await;
            let _ = store.cache_embeddings(&cfg.embedding_model, &fresh);
        }

        let all_vectors = candidates.iter().all(|c| vectors.contains_key(&c.label));
        match (block_vec, all_vectors) {
            (Some(bv), true) => {
                let scores = candidates
                    .iter()
                    .filter_map(|c| {
                        vectors.get(&c.label).map(|v| {
                            (
                                c.label.clone(),
                                crate::vector_store::cosine_similarity(&bv, v),
                            )
                        })
                    })
                    .collect();
                (scores, Some(bv))
            }
            (bv, _) => (Self::lexical_off_thread(block, candidates, floor).await, bv),
        }
    }

    /// `supersede`: label = block being replaced, related_to[0].label = its replacement.
    async fn memory_supersede(&self, params: MemoryParams) -> String {
        let old = params.label.clone().unwrap_or_default();
        let new = params
            .related_to
            .as_ref()
            .and_then(|r| r.first())
            .and_then(|v| v.get("label"))
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string();
        if old.is_empty() || new.is_empty() {
            return status(
                "❌",
                "Error",
                "supersede needs label (the old block) and related_to=[{\"label\": new block}]",
            );
        }
        let store = self.state.memory_store.lock().await;
        match store.supersede(&old, &new) {
            Ok(()) => status(
                "✅",
                "Superseded",
                &format!("'{old}' archived, replaced by '{new}'"),
            ),
            Err(e) => status("❌", "Error", &e.to_string()),
        }
    }

    /// `dismiss`: label and related_to[0].label are a queued pair that is not a duplicate.
    async fn memory_dismiss(&self, params: MemoryParams) -> String {
        let a = params.label.clone().unwrap_or_default();
        let b = params
            .related_to
            .as_ref()
            .and_then(|r| r.first())
            .and_then(|v| v.get("label"))
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string();
        if a.is_empty() || b.is_empty() {
            return status(
                "❌",
                "Error",
                "dismiss needs label and related_to=[{\"label\": the other block}]",
            );
        }
        let store = self.state.memory_store.lock().await;
        match store.dismiss_duplicate(&a, &b) {
            Ok(()) => status(
                "✅",
                "Dismissed",
                &format!("'{a}' and '{b}' will not be flagged again"),
            ),
            Err(e) => status("❌", "Error", &e.to_string()),
        }
    }

    /// `review`: list possible duplicates awaiting a decision.
    async fn memory_review(&self) -> String {
        let store = self.state.memory_store.lock().await;
        match store.review_queue() {
            Ok(q) if q.is_empty() => status("✅", "Review queue", "empty"),
            Ok(q) => {
                let mut lines = vec![status("⚠️", "Review queue", &format!("{} pairs", q.len()))];
                lines.extend(q.iter().map(|(a, b)| format!("- '{a}' ≈ '{b}'")));
                lines.push(
                    "Resolve with: delete one, 'supersede' (label=old, related_to=[{label:new}]), \
                     or 'dismiss' (same arguments) if they are not duplicates."
                        .to_string(),
                );
                lines.join("\n")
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
            Ok(mut blocks) => {
                if let Some(min) = params.min_importance {
                    blocks.retain(|b| b.importance >= min);
                }
                if params.decay_aware.unwrap_or(false) {
                    apply_decay_scoring(&mut blocks);
                }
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
                    return status("❌", "Error", &format!("memory block not found: '{label}'"))
                }
                Err(e) => return status("❌", "Error", &e.to_string()),
            };

            let combined = format!("{}\n{}", existing.content, new_content);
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
                block.limit = match memory_limit(limit) {
                    Ok(v) => v,
                    Err(e) => return status("❌", "Error", &e),
                };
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
            if let Some(v) = params.importance {
                block.importance = v;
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
                            block.content.chars().count(),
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
                limit: match params.limit {
                    Some(v) => match memory_limit(v) {
                        Ok(limit) => Some(limit),
                        Err(e) => return status("❌", "Error", &e),
                    },
                    None => None,
                },
                tags: params.tags.clone(),
                prediction: params.prediction.clone(),
                verify_by: params.verify_by.clone(),
                outcome: params.outcome.clone(),
                importance: params.importance,
            };

            match store.update_block(&label, &updates) {
                Ok(()) => {
                    let block = store.get_block(&label).ok().flatten();
                    let scope = block.as_ref().map(|b| b.scope.as_str()).unwrap_or("global");
                    let proj_info = block
                        .as_ref()
                        .and_then(|b| b.project.as_ref())
                        .map(|p| format!(", project={p}"))
                        .unwrap_or_default();
                    let content_len = block
                        .as_ref()
                        .map(|b| b.content.chars().count())
                        .unwrap_or(0);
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
                let content_len = block
                    .as_ref()
                    .map(|b| b.content.chars().count())
                    .unwrap_or(0);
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
                let lines = [
                    status("✅", "Consolidation complete", ""),
                    format!("**Evaluated**: {} blocks", result.total_evaluated),
                    format!("**Archived**: {} blocks", result.archived_count),
                    format!("**Dedup archived**: {} blocks", result.dedup_archived_count),
                    format!("**Merged**: {} blocks", result.merge_count),
                    format!("**Purged**: {} blocks", result.purged_count),
                    format!("**Flagged for review**: {} pairs", result.review_flagged),
                    format!("**Decay threshold**: {}", result.decay_threshold),
                ];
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
                let mut lines = vec![format!(
                    "### Related to '{label}' ({} connections)",
                    related.len()
                )];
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
                    _ => status("❌", "Error", &format!("memory block not found: '{label}'")),
                }
            }
            Err(e) => status("❌", "Error", &e.to_string()),
        }
    }

    async fn memory_recall(&self, params: MemoryParams) -> String {
        let valid_triggers = [
            "session_start",
            "before_task",
            "before_delegate",
            "on_failure",
        ];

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
                            // Traces lead with [ok]/[FAILED]; raw JSON would cut off the outcome.
                            let shown = match (
                                b.memory_type == TRACE_TYPE,
                                ReasoningTrace::parse(&b.content),
                            ) {
                                (true, Ok(t)) => preview(&t.summary(), 160),
                                _ => preview(&b.content, 100),
                            };
                            lines.push(format!(
                                "- **{}** (imp={:.2}): {}",
                                b.label, b.importance, shown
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

            let since = params
                .since
                .and_then(|s| match DateTime::parse_from_rfc3339(&s) {
                    Ok(dt) => Some(dt.with_timezone(&chrono::Utc)),
                    Err(_) => {
                        eprintln!("[openkb] Invalid 'since' datetime (ignored): {s}");
                        None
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
            tags: params
                .tags
                .clone()
                .unwrap_or_else(|| vec!["handoff".to_string()]),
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
                    block.content.chars().count()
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

        let outcome = self.write_block(&block).await;
        let store = self.state.memory_store.lock().await;
        match outcome {
            Ok(WriteOutcome::Merged { into, score }) => status(
                "🔀",
                "Merged",
                &format!("'{label}' duplicates '{into}' (similarity {score:.2}); folded in, no new block"),
            ),
            Ok(outcome) => {
                let saved = store.get_block(&label).ok().flatten();
                let dur = saved
                    .as_ref()
                    .map(|b| b.durability.as_str())
                    .unwrap_or("candidate");
                let mut msg = status(
                    "✅",
                    "Distilled",
                    &format!(
                        "'{}' (type=analysis, durability={}, {} chars)",
                        label,
                        dur,
                        content.chars().count()
                    ),
                );
                if let WriteOutcome::Review { with, score } = outcome {
                    msg.push_str(&format!(
                        "\n⚠️ possible duplicate of '{with}' (similarity {score:.2}); \
                         queued for review (memory action 'review')"
                    ));
                }
                msg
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
            Ok(None) => status("❌", "Error", &format!("memory block not found: '{label}'")),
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
