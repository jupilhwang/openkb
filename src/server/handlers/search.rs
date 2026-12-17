//! Search tool handlers: documents (BM25/FTS5/semantic/hybrid) and memory blocks.

use std::collections::HashMap;
use std::sync::atomic::Ordering;

use crate::bm25::BM25Search;
use crate::config::resolve_api_key;
use crate::fts5::FTS5Search;
use crate::hybrid::HybridSearch;
use crate::memory_blocks::{ListFilters, MemoryBlock};
use crate::memory_search::{rank_texts, SearchMode};
use crate::reranker::Reranker;
use crate::semantic::{OllamaEmbeddingClient, SemanticSearch};
use crate::tokenizer::tokenize;
use crate::types::{Document, HybridResult, SEARCH_EXCLUDED_PATH_PATTERNS, SNIPPET_MAX_LEN};
use crate::vector_store::VectorStore;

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
    /// Handle the search tool.
    pub async fn handle_search(&self, params: SearchParams) -> String {
        if let Some(ref doc_id) = params.doc_id {
            return self.search_by_doc_id(doc_id).await;
        }

        let mode = match params.mode.as_deref() {
            None => SearchMode::Hybrid,
            Some(raw) => match SearchMode::parse(raw) {
                Some(m) => m,
                None => {
                    return status(
                        "❌",
                        "Unsupported mode",
                        &format!(
                            "invalid mode '{raw}'. Use bm25, relevance, fts, semantic, hybrid, or expanded"
                        ),
                    )
                }
            },
        };

        let query = params.query.as_deref().unwrap_or("");
        let collection = params.collection.as_deref().unwrap_or("documents");
        let limit = params.limit.unwrap_or(5).clamp(1, 100) as usize;
        let path_excludes = params.path_excludes.as_deref();
        let expand = params.expand.unwrap_or(false)
            || params.mode.as_deref().map(|m| m.eq_ignore_ascii_case("expanded")).unwrap_or(false);

        match collection {
            "documents" => {
                self.search_documents(query, limit, path_excludes, mode, expand)
                    .await
            }
            "memory" => {
                self.search_memory(
                    query,
                    limit,
                    mode,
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
                let doc_result = self
                    .search_documents(query, limit, path_excludes, mode, expand)
                    .await;
                let memory_result = self
                    .search_memory(
                        query,
                        limit,
                        mode,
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

    /// Search indexed documents using the requested mode, degrading to BM25.
    pub(crate) async fn search_documents(
        &self,
        query: &str,
        limit: usize,
        path_excludes: Option<&[String]>,
        mode: SearchMode,
        expand: bool,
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

        let docs = self.state.documents.lock().await.clone();
        if docs.is_empty() {
            return status("ℹ️", "No documents", "no documents indexed yet");
        }

        let filtered: HashMap<String, Document> = docs
            .iter()
            .filter(|(_, d)| !is_path_excluded(&d.path, path_excludes))
            .map(|(id, d)| (id.clone(), d.clone()))
            .collect();

        let mut results = match mode {
            SearchMode::Bm25 | SearchMode::Fts => {
                self.bm25_search_docs(query, limit, &filtered).await
            }
            SearchMode::Semantic => match self.semantic_search_docs(query, limit, &filtered).await {
                Some(r) => r,
                None => self.bm25_search_docs(query, limit, &filtered).await,
            },
            SearchMode::Hybrid => {
                let expand_active = expand || self.state.config.query_expansion_enabled;
                match self
                    .hybrid_search_docs(query, limit, &filtered, expand_active)
                    .await
                {
                    Some(r) => r,
                    None => self.bm25_search_docs(query, limit, &filtered).await,
                }
            }
        };

        let tree = crate::context_tree::ContextTree::new(
            self.state
                .config
                .vfs_root
                .join(".meta")
                .join("context.json"),
        );
        for r in &mut results {
            if !r.path.is_empty() {
                r.context = tree.describe(&r.path);
            }
        }

        if results.is_empty() {
            return status(
                "ℹ️",
                "No results",
                &format!("no documents matching '{query}'"),
            );
        }

        format_document_results(&results)
    }

    async fn bm25_search_docs(
        &self,
        query: &str,
        limit: usize,
        docs: &HashMap<String, Document>,
    ) -> Vec<ScoredDocument> {
        let query_tokens = tokenize(query);
        let results = if self.state.bm25_ready.load(Ordering::Relaxed) {
            self.state
                .bm25_index
                .lock()
                .await
                .search(&query_tokens, limit * 3)
        } else {
            build_bm25_from_docs(docs, None).search(&query_tokens, limit * 3)
        };

        results
            .into_iter()
            .filter_map(|sr| {
                let doc = docs.get(&sr.id)?;
                Some(ScoredDocument {
                    id: sr.id,
                    path: doc.path.clone(),
                    score: sr.score,
                    snippet: extract_query_snippet(&doc.content, query),
                    detail: None,
                    context: None,
                })
            })
            .take(limit)
            .collect()
    }

    async fn semantic_search_docs(
        &self,
        query: &str,
        limit: usize,
        docs: &HashMap<String, Document>,
    ) -> Option<Vec<ScoredDocument>> {
        let db = self.state.doc_db.clone()?;
        let cfg = &self.state.config;
        let client = OllamaEmbeddingClient::new(&cfg.embedding_base_url, &cfg.embedding_model)
            .with_api_key(resolve_api_key(&cfg.embedding_base_url));
        let semantic = SemanticSearch::new(client, VectorStore::new(&cfg.embedding_model));
        let query_emb = semantic.embed_query(query).await?;
        let conn_guard = db.lock().await;
        let results = semantic
            .search_with_embedding(&conn_guard, &query_emb, limit * 3)
            .ok()?;
        drop(conn_guard);
        let out: Vec<ScoredDocument> = results
            .into_iter()
            .filter_map(|r| {
                let doc = docs.get(&r.id)?;
                Some(ScoredDocument {
                    id: r.id,
                    path: doc.path.clone(),
                    score: r.score,
                    snippet: extract_query_snippet(&doc.content, query),
                    detail: Some("semantic".to_string()),
                    context: None,
                })
            })
            .take(limit)
            .collect();
        (!out.is_empty()).then_some(out)
    }

    async fn hybrid_search_docs(
        &self,
        query: &str,
        limit: usize,
        docs: &HashMap<String, Document>,
        expand: bool,
    ) -> Option<Vec<ScoredDocument>> {
        let db = self.state.doc_db.clone()?;
        let cfg = &self.state.config;
        let fts5 = FTS5Search::new("").ok()?;
        let bm25 = if self.state.bm25_ready.load(Ordering::Relaxed) {
            Some(self.state.bm25_index.lock().await.clone())
        } else {
            Some(build_bm25_from_docs(docs, None))
        };
        let key = resolve_api_key(&cfg.embedding_base_url);
        let client =
            OllamaEmbeddingClient::new(&cfg.embedding_base_url, &cfg.embedding_model).with_api_key(key);
        let semantic = SemanticSearch::new(client, VectorStore::new(&cfg.embedding_model));
        let reranker = if cfg.use_reranker {
            Some(Reranker::http(
                &cfg.rerank_base_url,
                &cfg.rerank_model,
                resolve_api_key(&cfg.rerank_base_url),
            ))
        } else {
            None
        };
        let engine = HybridSearch::new(fts5, Some(semantic), bm25, reranker, None);
        let expanded_results = if expand {
            let expander = crate::query_expansion::QueryExpander::new(
                &cfg.query_expansion_base_url,
                &cfg.query_expansion_model,
                resolve_api_key(&cfg.query_expansion_base_url),
            );
            match expander.expand(query).await {
                Some(exp) if !exp.is_empty() => {
                    engine.search_expanded(&db, query, &exp, limit, docs).await.ok()
                }
                _ => None,
            }
        } else {
            None
        };
        let results = match expanded_results {
            Some(r) => r,
            None => engine.search(&db, query, limit, docs).await.ok()?,
        };
        let out: Vec<ScoredDocument> = results
            .into_iter()
            .filter_map(|r| hybrid_result_to_scored(r, query, docs))
            .take(limit)
            .collect();
        (!out.is_empty()).then_some(out)
    }

    /// Search memory blocks with filtering and BM25/FTS/hybrid ranking.
    pub(crate) async fn search_memory(
        &self,
        query: &str,
        limit: usize,
        mode: SearchMode,
        params: MemorySearchParams<'_>,
    ) -> String {
        let store = self.state.memory_store.lock().await;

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

        let mut candidates: Vec<MemoryBlock> = blocks;

        if !query.is_empty() {
            let texts: Vec<String> = candidates
                .iter()
                .map(|b| format!("{} {} {}", b.label, b.description, b.content))
                .collect();
            let ranked = rank_texts(&texts, query, mode, usize::MAX);
            candidates = ranked
                .into_iter()
                .filter_map(|(idx, _)| candidates.get(idx).cloned())
                .collect();
        }

        if let Some(tags) = params.tags {
            candidates.retain(|b| tags.iter().all(|t| b.tags.contains(t)));
        }

        if let Some(min_imp) = params.min_importance {
            candidates.retain(|b| b.importance >= min_imp);
        }

        if let Some(max_days) = params.max_age_days {
            let now = chrono::Utc::now();
            candidates.retain(|b| {
                let ts = b.last_accessed.as_deref().or(b.created_at.as_deref());
                match ts {
                    Some(ts_str) => match chrono::DateTime::parse_from_rfc3339(ts_str) {
                        Ok(dt) => {
                            let age_days = (now - dt.with_timezone(&chrono::Utc))
                                .num_seconds()
                                .max(0) as f64
                                / 86400.0;
                            age_days <= max_days as f64
                        }
                        Err(_) => true,
                    },
                    None => true,
                }
            });
        }

        if params.decay_aware {
            apply_decay_scoring(&mut candidates);
        }

        candidates.truncate(limit);

        if candidates.is_empty() {
            return status(
                "ℹ️",
                "No results",
                &format!("no memory blocks matching '{query}'"),
            );
        }

        for block in &candidates {
            let _ = store.increment_frequency(&block.label);
        }

        format_matched_blocks(&candidates, params.decay_aware)
    }
}

fn hybrid_result_to_scored(
    r: HybridResult,
    query: &str,
    docs: &HashMap<String, Document>,
) -> Option<ScoredDocument> {
    let doc = docs.get(&r.id)?;
    let snippet = r
        .snippet
        .unwrap_or_else(|| extract_query_snippet(&doc.content, query));
    Some(ScoredDocument {
        id: r.id,
        path: doc.path.clone(),
        score: r.score,
        snippet,
        detail: Some(format!(
            "bm25={:.3} fts={:.3} sem={:.3} rerank={:.3}",
            r.bm25_score, r.fts5_score, r.semantic_score, r.rerank_score
        )),
        context: None,
    })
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
    detail: Option<String>,
    context: Option<String>,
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
fn build_bm25_from_docs(
    docs: &HashMap<String, Document>,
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
            let start = content.floor_char_boundary(start);
            let end = content.floor_char_boundary(end);
            let prefix = if start > 0 { "..." } else { "" };
            let suffix = if end < content.len() { "..." } else { "" };
            return format!("{prefix}{}{suffix}", &content[start..end]);
        }
    }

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
        if let Some(detail) = &r.detail {
            let _ = writeln!(output, "**Signals**: {detail}");
        }
        if let Some(context) = &r.context {
            let _ = writeln!(output, "**Context**: {context}");
        }
        let _ = writeln!(output, "> {}", r.snippet.replace('\n', "\n> "));
        output.push('\n');
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::memory_blocks::MemoryBlockStore;
    use crate::server::state::AppState;
    use crate::server::{McpServer, SearchParams};
    use std::sync::Arc;

    fn test_server() -> (tempfile::TempDir, McpServer) {
        let dir = tempfile::TempDir::new().unwrap();
        let config = Config {
            search_root: dir.path().to_path_buf(),
            db_path: dir.path().join("index.sqlite"),
            cache_dir: dir.path().to_path_buf(),
            vfs_root: dir.path().join("vfs"),
            embedding_model: "Qwen3-Embedding-0.6B-bf16".to_string(),
            embedding_base_url: "http://127.0.0.1:1/v1".to_string(),
            rerank_base_url: "http://127.0.0.1:1/v1".to_string(),
            rerank_model: "r".to_string(),
            query_expansion_base_url: "http://127.0.0.1:1/v1".to_string(),
            query_expansion_model: "e".to_string(),
            query_expansion_enabled: false,
            use_reranker: false,
            memory_max_entries: 2000,
            memory_max_bytes: 10_485_760,
            memory_purge_grace_days: 30,
            maintenance_interval_minutes: 30,
        };
        let conn = crate::server::open_doc_db(&config.db_path, &config.embedding_model).unwrap();
        let state = AppState::new(config, MemoryBlockStore::in_memory().unwrap()).with_doc_db(conn);
        (dir, McpServer::new(Arc::new(state)))
    }

    fn make_doc(id: &str, content: &str, path: &str) -> Document {
        Document {
            id: id.to_string(),
            content: content.to_string(),
            path: path.to_string(),
            modified_at: 0,
            indexed_at: 0,
            freshness_bucket: String::new(),
            retention_signal: String::new(),
            parent_id: None,
            content_type: String::new(),
        }
    }

    async fn seed_docs(server: &McpServer) {
        let docs = vec![
            make_doc("d1", "rust hybrid search implementation", "/docs/a.md"),
            make_doc("d2", "cooking recipe for pasta", "/docs/b.md"),
        ];
        let mut map = server.state.documents.lock().await;
        let mut bm25 = server.state.bm25_index.lock().await;
        for d in &docs {
            let tokens = tokenize(&d.content);
            bm25.add_document(&d.id, &tokens);
            map.insert(d.id.clone(), d.clone());
        }
        drop(bm25);
        drop(map);
        if let Some(db) = &server.state.doc_db {
            let conn = db.lock().await;
            let fts = FTS5Search::new("").unwrap();
            fts.upsert(&conn, "d1", "rust hybrid search implementation", "/docs/a.md", 0, "prose")
                .unwrap();
        }
        server.state.indexing_complete.store(true, Ordering::Relaxed);
        server.state.bm25_ready.store(true, Ordering::Relaxed);
    }

    fn search_params(mode: &str) -> SearchParams {
        SearchParams {
            query: Some("hybrid search".to_string()),
            collection: Some("documents".to_string()),
            mode: Some(mode.to_string()),
            limit: Some(5),
            doc_id: None,
            tags: None,
            min_importance: None,
            max_age_days: None,
            decay_aware: None,
            path_excludes: None,
            project: None,
            expand: None,
        }
    }

    #[tokio::test]
    async fn document_search_bm25_mode() {
        let (_dir, server) = test_server();
        seed_docs(&server).await;
        let out = server.handle_search(search_params("bm25")).await;
        assert!(out.contains("d1"), "got: {out}");
        assert!(!out.contains("d2"), "got: {out}");
    }

    #[tokio::test]
    async fn document_search_hybrid_degrades_to_bm25_without_embedding() {
        let (_dir, server) = test_server();
        seed_docs(&server).await;
        let out = server.handle_search(search_params("hybrid")).await;
        assert!(out.contains("d1"), "got: {out}");
        assert!(out.contains("Signals"), "got: {out}");
    }

    #[tokio::test]
    async fn document_search_semantic_falls_back_when_unreachable() {
        let (_dir, server) = test_server();
        seed_docs(&server).await;
        let out = server.handle_search(search_params("semantic")).await;
        assert!(out.contains("d1"), "got: {out}");
    }

    #[tokio::test]
    async fn search_results_include_context_metadata() {
        let (dir, server) = test_server();
        seed_docs(&server).await;
        let tree = crate::context_tree::ContextTree::new(
            dir.path().join("vfs/.meta/context.json"),
        );
        tree.add("/docs", "project documentation").unwrap();
        let out = server.handle_search(search_params("bm25")).await;
        assert!(out.contains("**Context**: project documentation"), "got: {out}");
    }

    #[tokio::test]
    async fn expanded_mode_degrades_to_normal_search() {
        let (_dir, server) = test_server();
        seed_docs(&server).await;
        let out = server.handle_search(search_params("expanded")).await;
        assert!(out.contains("d1"), "got: {out}");
    }

    #[tokio::test]
    async fn invalid_mode_reports_error() {
        let (_dir, server) = test_server();
        let out = server.handle_search(search_params("bogus")).await;
        assert!(out.contains("invalid mode"), "got: {out}");
    }
}
