//! Search tool handlers.
//!
//! Implements the `memory_search` tool functionality.

use std::sync::atomic::Ordering;

use crate::bm25::BM25Search;
use crate::memory_blocks::{ListFilters, MemoryBlock};
use crate::tokenizer::tokenize;
use crate::types::{Document, SEARCH_EXCLUDED_PATH_PATTERNS, SNIPPET_MAX_LEN};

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

        // Validate mode param: only bm25/relevance are currently supported
        if let Some(ref mode) = params.mode {
            let mode_lower = mode.to_lowercase();
            if mode_lower != "bm25" && mode_lower != "relevance" {
                return status(
                    "ℹ️",
                    "Unsupported mode",
                    &format!(
                        "Only bm25 mode is currently supported for document search. \
                         Semantic/hybrid modes are planned. Requested: '{mode}'"
                    ),
                );
            }
        }

        let query = params.query.as_deref().unwrap_or("");
        let collection = params.collection.as_deref().unwrap_or("documents");
        let limit = params.limit.unwrap_or(5).clamp(1, 100) as usize;
        let path_excludes = params.path_excludes.as_deref();

        match collection {
            "documents" => self.search_documents(query, limit, path_excludes).await,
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
                let doc_result = self.search_documents(query, limit, path_excludes).await;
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
                format!("## Documents\n\n{doc_result}\n\n## Memory\n\n{memory_result}")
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

    /// Search indexed documents using BM25 scoring.
    ///
    /// Uses the pre-built BM25 index from AppState (populated by boot_index).
    /// Falls back to on-the-fly indexing if bm25_ready is false but
    /// indexing_complete is true.
    pub(crate) async fn search_documents(
        &self,
        query: &str,
        limit: usize,
        path_excludes: Option<&[String]>,
    ) -> String {
        if !self.state.indexing_complete.load(Ordering::Relaxed) {
            return status(
                "⏳",
                "Indexing in progress",
                "document index is still building, try again shortly",
            );
        }

        if query.trim().is_empty() {
            return status(
                "ℹ️",
                "No query",
                "provide a query to search documents",
            );
        }

        let query_tokens = tokenize(query);

        // Collect scored results while holding the lock, then release before formatting
        let scored: Vec<ScoredDocument> = {
            let docs = self.state.documents.lock().await;
            if docs.is_empty() {
                return status("ℹ️", "No documents", "no documents indexed yet");
            }

            // Use pre-built BM25 index if ready, otherwise build on-the-fly
            let results = if self.state.bm25_ready.load(Ordering::Relaxed) {
                let bm25 = self.state.bm25_index.lock().await;
                bm25.search(&query_tokens, limit * 3)
            } else {
                let bm25 = build_bm25_from_docs(&docs, path_excludes);
                bm25.search(&query_tokens, limit * 3)
            };

            // Enrich results: apply path filtering, extract snippets
            results
                .into_iter()
                .filter_map(|sr| {
                    let doc = docs.get(&sr.id)?;
                    if is_path_excluded(&doc.path, path_excludes) {
                        return None;
                    }
                    let snippet = extract_query_snippet(&doc.content, query);
                    Some(ScoredDocument {
                        id: sr.id,
                        path: doc.path.clone(),
                        score: sr.score,
                        snippet,
                    })
                })
                .take(limit)
                .collect()
        }; // docs lock released here

        if scored.is_empty() {
            return status(
                "ℹ️",
                "No results",
                &format!("no documents matching '{query}'"),
            );
        }

        format_document_results(&scored)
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

// ---------------------------------------------------------------------------
// Document search helpers
// ---------------------------------------------------------------------------

/// A scored document result ready for formatting.
struct ScoredDocument {
    id: String,
    path: String,
    score: f64,
    snippet: String,
}

/// Check if a document path should be excluded.
fn is_path_excluded(path: &str, custom_excludes: Option<&[String]>) -> bool {
    for pattern in SEARCH_EXCLUDED_PATH_PATTERNS {
        if path.contains(pattern) {
            return true;
        }
    }
    if let Some(excludes) = custom_excludes {
        for pattern in excludes {
            if path.contains(pattern.as_str()) {
                return true;
            }
        }
    }
    false
}

/// Build a BM25 index on-the-fly from a documents HashMap.
///
/// Used as fallback when the pre-built index is not yet ready.
fn build_bm25_from_docs(
    docs: &std::collections::HashMap<String, Document>,
    path_excludes: Option<&[String]>,
) -> BM25Search {
    let mut bm25 = BM25Search::new();
    for (id, doc) in docs.iter() {
        if is_path_excluded(&doc.path, path_excludes) {
            continue;
        }
        let tokens = tokenize(&doc.content);
        bm25.add_document(id, &tokens);
    }
    bm25
}

/// Extract a snippet around the first query term match.
fn extract_query_snippet(content: &str, query: &str) -> String {
    let content_lower = content.to_lowercase();
    let terms: Vec<&str> = query.split_whitespace().collect();

    for term in &terms {
        let term_lower = term.to_lowercase();
        if let Some(idx) = content_lower.find(&term_lower) {
            let start = idx.saturating_sub(SNIPPET_MAX_LEN / 3);
            let end = (start + SNIPPET_MAX_LEN).min(content.len());
            // Ensure we don't split UTF-8
            let start = content.floor_char_boundary(start);
            let end = content.floor_char_boundary(end);
            let prefix = if start > 0 { "..." } else { "" };
            let suffix = if end < content.len() { "..." } else { "" };
            return format!("{prefix}{}{suffix}", &content[start..end]);
        }
    }

    // Fallback: beginning of content
    let end = content.len().min(SNIPPET_MAX_LEN);
    let end = content.floor_char_boundary(end);
    let suffix = if end < content.len() { "..." } else { "" };
    format!("{}{suffix}", &content[..end])
}

/// Format scored document results into markdown output.
fn format_document_results(results: &[ScoredDocument]) -> String {
    let mut output = String::with_capacity(results.len() * 150);
    for (i, r) in results.iter().enumerate() {
        use std::fmt::Write;
        let _ = writeln!(output, "### {}. {} (score: {:.4})", i + 1, r.id, r.score);
        if !r.path.is_empty() {
            let _ = writeln!(output, "**Path**: {}", r.path);
        }
        let _ = writeln!(output, "> {}", r.snippet.replace('\n', "\n> "));
        output.push('\n');
    }
    output
}
