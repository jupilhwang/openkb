//! Search tool handlers.
//!
//! Implements the `memory_search` tool functionality.

use crate::memory_blocks::{ListFilters, MemoryBlock};

use super::super::format::{format_matched_blocks, status};
use super::super::params::SearchParams;
use super::super::McpServer;

/// Bundled filter parameters for memory search.
pub(crate) struct MemorySearchParams<'a> {
    pub tags: Option<&'a [String]>,
    pub min_importance: Option<f64>,
    pub max_age_days: Option<i64>,
    pub decay_aware: bool,
    pub project: Option<&'a str>,
}

impl McpServer {
    /// Handle the memory_search tool.
    pub async fn handle_search(&self, params: SearchParams) -> String {
        // Direct document retrieval by ID
        if let Some(ref doc_id) = params.doc_id {
            return self.search_by_doc_id(doc_id).await;
        }

        let query = params.query.as_deref().unwrap_or("");
        let collection = params.collection.as_deref().unwrap_or("documents");
        let limit = params.limit.unwrap_or(5).clamp(1, 100) as usize;

        match collection {
            "documents" => {
                status(
                    "ℹ️",
                    "Documents search",
                    "document hybrid search not yet wired (use memory collection)",
                )
            }
            "memory" => {
                self.search_memory(
                    query,
                    limit,
                    MemorySearchParams {
                        tags: params.tags.as_deref(),
                        min_importance: params.min_importance,
                        max_age_days: params.max_age_days,
                        decay_aware: params.decay_aware.unwrap_or(false),
                        project: params.project.as_deref(),
                    },
                )
                .await
            }
            "all" => {
                // Search memory (documents not yet wired)
                let memory_result = self
                    .search_memory(
                        query,
                        limit,
                        MemorySearchParams {
                            tags: params.tags.as_deref(),
                            min_importance: params.min_importance,
                            max_age_days: params.max_age_days,
                            decay_aware: params.decay_aware.unwrap_or(false),
                            project: params.project.as_deref(),
                        },
                    )
                    .await;
                format!("## Memory\n\n{memory_result}")
            }
            other => status(
                "❌",
                "Error",
                &format!(
                    "invalid collection: '{other}'. Use 'documents', 'memory', or 'all'"
                ),
            ),
        }
    }

    /// Search for a document by ID.
    pub(crate) async fn search_by_doc_id(&self, doc_id: &str) -> String {
        let docs = self.state.documents.lock().await;
        match docs.get(doc_id) {
            Some(doc) => {
                let path_info = if doc.path.is_empty() {
                    String::new()
                } else {
                    format!("\n**Path**: {}", doc.path)
                };
                let parent_info = match &doc.parent_id {
                    Some(pid) if !pid.is_empty() => format!("\n**Parent**: {pid}"),
                    _ => String::new(),
                };
                format!("### {}{path_info}{parent_info}\n\n{}", doc.id, doc.content)
            }
            None => status("❌", "Error", &format!("document not found: {doc_id}")),
        }
    }

    /// Search memory blocks with filtering.
    pub(crate) async fn search_memory(
        &self,
        query: &str,
        limit: usize,
        params: MemorySearchParams<'_>,
    ) -> String {
        let store = self.state.memory_store.lock().await;

        // Build filters
        let filters = ListFilters {
            scope: Some("all".to_string()),
            project: params.project.map(|p| p.to_string()),
            include_global: params.project.is_some(),
            include_event_logs: false,
            ..Default::default()
        };

        let blocks = match store.list_blocks(&filters) {
            Ok(blocks) => blocks,
            Err(e) => return status("❌", "Error", &format!("memory list failed: {e}")),
        };

        // Simple text matching (full hybrid search not wired yet)
        let mut matched: Vec<MemoryBlock> = if query.is_empty() {
            blocks
        } else {
            let query_lower = query.to_lowercase();
            blocks
                .into_iter()
                .filter(|b| {
                    b.label.to_lowercase().contains(&query_lower)
                        || b.content.to_lowercase().contains(&query_lower)
                        || b.description.to_lowercase().contains(&query_lower)
                })
                .collect()
        };

        // Apply tag filtering
        if let Some(tags) = params.tags {
            matched.retain(|b| tags.iter().all(|t| b.tags.contains(t)));
        }

        // Apply importance filtering
        if let Some(min_imp) = params.min_importance {
            matched.retain(|b| b.importance >= min_imp);
        }

        // Apply age filtering
        if let Some(max_days) = params.max_age_days {
            let now = chrono::Utc::now();
            matched.retain(|b| {
                let ts = b.last_accessed.as_deref().or(b.created_at.as_deref());
                match ts {
                    Some(ts_str) => {
                        match chrono::DateTime::parse_from_rfc3339(ts_str) {
                            Ok(dt) => {
                                let age_days = (now - dt.with_timezone(&chrono::Utc))
                                    .num_seconds()
                                    .max(0) as f64
                                    / 86400.0;
                                age_days <= max_days as f64
                            }
                            Err(_) => true, // keep on parse error
                        }
                    }
                    None => true, // keep if no timestamp
                }
            });
        }

        // Apply decay-aware scoring
        if params.decay_aware {
            apply_decay_scoring(&mut matched);
        }

        matched.truncate(limit);

        if matched.is_empty() {
            return status(
                "ℹ️",
                "No results",
                &format!("no memory blocks matching '{query}'"),
            );
        }

        // Track access frequency
        for block in &matched {
            let _ = store.increment_frequency(&block.label);
        }

        format_matched_blocks(&matched, params.decay_aware)
    }
}

/// Compute decay_score for each block and sort by decay_score descending.
fn apply_decay_scoring(blocks: &mut [MemoryBlock]) {
    let now = chrono::Utc::now();
    for b in blocks.iter_mut() {
        let recency_ref = b.last_accessed.as_deref().or(b.created_at.as_deref());
        let age_days = match recency_ref {
            Some(ts) => match chrono::DateTime::parse_from_rfc3339(ts) {
                Ok(dt) => {
                    (now - dt.with_timezone(&chrono::Utc))
                        .num_seconds()
                        .max(0) as f64
                        / 86400.0
                }
                Err(_) => 0.0,
            },
            None => 0.0,
        };
        b.decay_score = b.importance * (-0.03 * age_days).exp();
    }
    blocks.sort_by(|a, b| {
        b.decay_score
            .partial_cmp(&a.decay_score)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
}
